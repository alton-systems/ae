//! Destaque de sintaxe (docs/decisions/0010-destaque-de-sintaxe.md):
//! Rust e TOML via Tree-sitter (`highlights.scm` próprios, curados —
//! ver a pasta `queries/`), Markdown por escaneamento de texto, mesma
//! razão que `crate::markdown` já usa pra símbolos ("não precisa de
//! uma gramática pra algo tão simples"). Qualquer outra extensão, ou
//! `syntax = false` (`ae-config`), não destaca nada.
//!
//! Dois cuidados de desempenho (item 2 do roadmap desta etapa):
//! - **Só as linhas visíveis**: [`Highlighter::highlights`] recebe o
//!   intervalo de bytes da tela e limita a busca a ele
//!   (`QueryCursor::set_byte_range`, via `InactiveQueryCursor::new`) —
//!   nunca percorre o arquivo inteiro a cada frame.
//! - **Parse incremental**: [`Highlighter::apply_edit`] descreve só a
//!   edição (posição, texto removido, texto inserido) e deixa o
//!   `tree-house-bindings` reaproveitar as subárvores que não
//!   mudaram, em vez de reanalisar o arquivo inteiro a cada tecla.
//!
//! O escaneamento de Markdown não tem as duas otimizações acima — não
//! há árvore incremental pra manter, e o estado de "dentro de uma
//! cerca de código" só se sabe lendo do início do arquivo. Um
//! escaneamento linear por comentário/cerca/link é barato o
//! suficiente (é o mesmo tipo de trabalho que `crate::markdown` já
//! faz pra títulos) pra não precisar da mesma técnica — ver a ADR.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use tree_house_bindings::{Grammar, InactiveQueryCursor, Parser, Point, Query, Tree};

use crate::input::StrInput;
use crate::markdown;
use crate::rust;

/// Um escopo de destaque — o vocabulário inteiro que o tema padrão
/// ("fossa", `ae-config`) e qualquer tema de usuário têm pra
/// trabalhar. Deliberadamente pequeno (item 3 do roadmap: "tema
/// contido"): função, variável e qualquer outro identificador comum
/// não tem escopo nenhum — ficam na cor normal do texto, que é
/// exatamente o que já acontece quando nenhum `HighlightSpan` cobre
/// aquele trecho.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Comment,
    Keyword,
    String,
    Number,
    Constant,
    Type,
    /// The name of a function or a type where it is defined.
    Definition,
    /// Brackets and what separates: `( , ; :`.
    Punctuation,
    /// `=`, `+`, `->`.
    Operator,
    /// `self`.
    Builtin,
    /// Título de Markdown (`#`, `##`, ...).
    Heading,
    /// Código de Markdown — bloco cercado (` ``` `) ou span inline
    /// (`` `código` ``).
    Code,
    /// Link de Markdown (`[texto](url)`), incluindo os dois.
    Link,
}

impl Scope {
    /// O nome usado como chave na tabela de tema (`ae-config`) — o
    /// mesmo nome que a captura `@nome` do `highlights.scm` usa, pra
    /// que adicionar um escopo seja só adicionar as duas pontas (ver
    /// `docs/decisions/0010-destaque-de-sintaxe.md`, "como adicionar
    /// uma linguagem nova").
    pub fn key(self) -> &'static str {
        match self {
            Scope::Comment => "comment",
            Scope::Keyword => "keyword",
            Scope::String => "string",
            Scope::Number => "number",
            Scope::Constant => "constant",
            Scope::Type => "type",
            Scope::Definition => "definition",
            Scope::Punctuation => "punctuation",
            Scope::Operator => "operator",
            Scope::Builtin => "builtin",
            Scope::Heading => "heading",
            Scope::Code => "code",
            Scope::Link => "link",
        }
    }

    fn from_key(key: &str) -> Option<Scope> {
        Some(match key {
            "comment" => Scope::Comment,
            "keyword" => Scope::Keyword,
            "string" => Scope::String,
            "number" => Scope::Number,
            "constant" => Scope::Constant,
            "type" => Scope::Type,
            "definition" => Scope::Definition,
            "punctuation" => Scope::Punctuation,
            "operator" => Scope::Operator,
            "builtin" => Scope::Builtin,
            "heading" => Scope::Heading,
            "code" => Scope::Code,
            "link" => Scope::Link,
            _ => return None,
        })
    }
}

/// Um trecho destacado — intervalo de bytes (meio-aberto) mais o
/// escopo. Quem desenha (`ae`) decide a cor/negrito/itálico de
/// cada escopo pelo tema; este crate nunca sabe de cor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start_byte: u32,
    pub end_byte: u32,
    pub scope: Scope,
}

/// Uma edição do documento, descrita do jeito que
/// [`Highlighter::apply_edit`] precisa — sem expor nenhum tipo de
/// `tree-house-bindings` (isolamento do crate, `lib.rs`). `removed`/
/// `inserted` são o texto exato (não só a contagem), igual a
/// `ae_text::TextChange` — é o que permite calcular o fim da
/// edição em bytes sem precisar do documento antes dela.
pub struct Edit<'a> {
    pub start_byte: u32,
    /// Linha e coluna (em **bytes** dentro da linha) de `start_byte` —
    /// como a linha antes da edição é idêntica até esse ponto, vale
    /// tanto pro texto antes quanto depois dela.
    pub start_point: (u32, u32),
    pub removed: &'a str,
    pub inserted: &'a str,
}

/// Linguagens com destaque via Tree-sitter — Markdown não entra aqui
/// (escaneamento de texto, `crate::markdown`), e qualquer outra
/// extensão não tem destaque nenhum.
#[derive(Clone, Copy)]
enum Lang {
    Rust,
    Toml,
}

struct CompiledQuery {
    query: Query,
    /// Indexado por `Capture::idx()` — `None` pra qualquer captura que
    /// `Scope::from_key` não reconheça (não deveria acontecer com os
    /// `highlights.scm` deste crate, mas um nome de captura errado
    /// nunca deveria ser um panic em tempo de destaque).
    capture_scopes: Vec<Option<Scope>>,
}

impl CompiledQuery {
    fn new(grammar: Grammar, source: &str) -> Self {
        let query = Query::new(grammar, source, |_, _| Ok(()))
            .expect("highlights.scm embutido deveria compilar — ver crates/ae-syntax/queries/");
        let capture_scopes = query
            .captures()
            .map(|(_, name)| Scope::from_key(name))
            .collect();
        CompiledQuery {
            query,
            capture_scopes,
        }
    }
}

fn rust_query() -> &'static CompiledQuery {
    static QUERY: OnceLock<CompiledQuery> = OnceLock::new();
    QUERY.get_or_init(|| {
        CompiledQuery::new(
            rust::grammar(),
            include_str!("../queries/rust/highlights.scm"),
        )
    })
}

fn toml_grammar() -> Grammar {
    tree_sitter_toml_ng::LANGUAGE
        .try_into()
        .expect("a gramática TOML embutida é incompatível com o runtime embutido (ABI)")
}

fn toml_query() -> &'static CompiledQuery {
    static QUERY: OnceLock<CompiledQuery> = OnceLock::new();
    QUERY.get_or_init(|| {
        CompiledQuery::new(
            toml_grammar(),
            include_str!("../queries/toml/highlights.scm"),
        )
    })
}

impl Lang {
    fn for_path(path: Option<&Path>) -> Option<Lang> {
        match path?.extension().and_then(|ext| ext.to_str())? {
            "rs" => Some(Lang::Rust),
            "toml" => Some(Lang::Toml),
            _ => None,
        }
    }

    fn grammar(self) -> Grammar {
        match self {
            Lang::Rust => rust::grammar(),
            Lang::Toml => toml_grammar(),
        }
    }

    fn compiled_query(self) -> &'static CompiledQuery {
        match self {
            Lang::Rust => rust_query(),
            Lang::Toml => toml_query(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many times a file was parsed from nothing on this thread,
    /// rather than from the tree it had: work a test can count, where
    /// timing it would depend on how busy the machine is.
    static FULL_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The count [`FULL_PARSES`] keeps, which this resets.
#[cfg(test)]
fn take_full_parses() -> usize {
    FULL_PARSES.with(|count| count.replace(0))
}

/// Parses `source`, from `old` (already told of the edits, with
/// `Tree::edit`) when there is one: then tree-sitter parses again only
/// what the edits touched.
fn parse(parser: &mut Parser, source: &str, old: Option<&Tree>) -> Option<Tree> {
    #[cfg(test)]
    if old.is_none() {
        FULL_PARSES.with(|count| count.set(count.get() + 1));
    }
    parser.parse(StrInput { text: source }, old)
}

struct TreeSitterState {
    lang: Lang,
    parser: Parser,
    tree: Tree,
}

impl TreeSitterState {
    fn new(lang: Lang, source: &str) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_grammar(lang.grammar())
            .expect("gramática embutida sempre compatível com o runtime embutido — ver rust.rs");
        let tree = parse(&mut parser, source, None)?;
        Some(TreeSitterState { lang, parser, tree })
    }

    fn apply_edit(&mut self, edit: &Edit, new_source: &str) {
        self.apply_edits(std::slice::from_ref(edit), new_source);
    }

    /// Every edit applied to the tree, in order, then **one**
    /// incremental reparse — for the many regions of one multi-cursor
    /// edit (docs/decisions/0018-multiple-selections.md §7).
    fn apply_edits(&mut self, edits: &[Edit], new_source: &str) {
        for edit in edits {
            self.edit_tree(edit);
        }
        if let Some(new_tree) = parse(&mut self.parser, new_source, Some(&self.tree)) {
            self.tree = new_tree;
        }
    }

    fn edit_tree(&mut self, edit: &Edit) {
        let start_point = Point {
            row: edit.start_point.0,
            col: edit.start_point.1,
        };
        let input_edit = tree_house_bindings::InputEdit {
            start_byte: edit.start_byte,
            old_end_byte: edit.start_byte + edit.removed.len() as u32,
            new_end_byte: edit.start_byte + edit.inserted.len() as u32,
            start_point,
            old_end_point: advance_point(start_point, edit.removed),
            new_end_point: advance_point(start_point, edit.inserted),
        };
        self.tree.edit(&input_edit);
    }

    fn highlights(&self, source: &str, byte_range: Range<u32>) -> Vec<HighlightSpan> {
        let compiled = self.lang.compiled_query();
        let root = self.tree.root_node();
        let cursor = InactiveQueryCursor::new(byte_range, u32::MAX);
        let mut cursor = cursor.execute_query(&compiled.query, &root, StrInput { text: source });

        // Captures come by where they start, the longest first, then in
        // the query file's order. So on one node the first pattern of
        // the file wins, and the spans never overlap: the `/` that a
        // doc comment has inside stays the comment's.
        let mut spans: Vec<HighlightSpan> = Vec::new();
        while let Some((query_match, idx)) = cursor.next_matched_node() {
            let matched = query_match.matched_node(idx);
            let covered = spans.last().map_or(0, |span| span.end_byte);
            if matched.node.start_byte() < covered {
                continue;
            }
            if let Some(scope) = compiled
                .capture_scopes
                .get(matched.capture.idx())
                .copied()
                .flatten()
            {
                spans.push(HighlightSpan {
                    start_byte: matched.node.start_byte(),
                    end_byte: matched.node.end_byte(),
                    scope,
                });
            }
        }
        spans
    }
}

/// Até onde `point` avança depois de atravessar `text` — pra computar
/// `old_end_point`/`new_end_point` de um [`tree_house_bindings::InputEdit`]
/// a partir só do texto removido/inserido (nunca do rope antes da
/// edição, que `ae_text::Document` não guarda).
fn advance_point(start: Point, text: &str) -> Point {
    match text.rfind('\n') {
        Some(last_newline) => Point {
            row: start.row + text.matches('\n').count() as u32,
            col: (text.len() - last_newline - 1) as u32,
        },
        None => Point {
            row: start.row,
            col: start.col + text.len() as u32,
        },
    }
}

enum Backend {
    None,
    Markdown,
    TreeSitter(TreeSitterState),
}

/// O destaque de sintaxe de **um** documento aberto — guarda a árvore
/// Tree-sitter entre edições (quando a linguagem usa uma) pra que
/// `apply_edit` seja incremental. Quem chama (`ae`) mantém um
/// `Highlighter` por buffer, criado com [`Highlighter::new`] ao abrir
/// e atualizado a cada edição confirmada do `Document`.
pub struct Highlighter {
    backend: Backend,
}

impl Highlighter {
    /// `enabled` é a opção `syntax` de `ae-config` — `false` desliga
    /// o destaque mesmo numa linguagem suportada, do mesmo jeito que
    /// uma extensão desconhecida.
    pub fn new(path: Option<&Path>, enabled: bool, source: &str) -> Self {
        if !enabled {
            return Highlighter {
                backend: Backend::None,
            };
        }
        if matches!(
            path.and_then(|p| p.extension()).and_then(|e| e.to_str()),
            Some("md") | Some("markdown")
        ) {
            return Highlighter {
                backend: Backend::Markdown,
            };
        }
        let backend = match Lang::for_path(path).and_then(|lang| TreeSitterState::new(lang, source))
        {
            Some(state) => Backend::TreeSitter(state),
            None => Backend::None,
        };
        Highlighter { backend }
    }

    /// Atualiza a árvore depois de uma edição confirmada — sem
    /// efeito em Markdown (nenhuma árvore a manter) ou quando não há
    /// destaque (`Backend::None`).
    pub fn apply_edit(&mut self, edit: &Edit, new_source: &str) {
        if let Backend::TreeSitter(state) = &mut self.backend {
            state.apply_edit(edit, new_source);
        }
    }

    /// Several edits made one after another — each in the text the
    /// earlier ones left — then one reparse of `new_source`, the text
    /// after all of them (docs/decisions/0018-multiple-selections.md
    /// §7). Same effect as [`Highlighter::apply_edit`] edit by edit,
    /// without a parse per edit.
    pub fn apply_edits(&mut self, edits: &[Edit], new_source: &str) {
        if let Backend::TreeSitter(state) = &mut self.backend {
            state.apply_edits(edits, new_source);
        }
    }

    /// Os trechos destacados que tocam `byte_range` — nunca o arquivo
    /// inteiro (item 2 do roadmap). `source` é o texto atual completo;
    /// quem chama já o tem à mão (`Document::full_text`), e este
    /// método não guarda cópia nenhuma dele.
    pub fn highlights(&self, source: &str, byte_range: Range<u32>) -> Vec<HighlightSpan> {
        match &self.backend {
            Backend::None => Vec::new(),
            Backend::Markdown => markdown::highlights(source, byte_range),
            Backend::TreeSitter(state) => state.highlights(source, byte_range),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn span(spans: &[HighlightSpan], text: &str, source: &str) -> HighlightSpan {
        let start = source.find(text).unwrap() as u32;
        *spans
            .iter()
            .find(|s| s.start_byte == start)
            .unwrap_or_else(|| panic!("nenhum destaque começando em {text:?}: {spans:?}"))
    }

    #[test]
    fn several_edits_with_one_reparse_match_a_fresh_parse() {
        let before = "fn a() { 1 }\nfn b() { 2 }\n";
        let after = "fn a() { \"x\"1 }\nfn b() { \"x\"2 }\n";
        let path = PathBuf::from("a.rs");
        let mut highlighter = Highlighter::new(Some(&path), true, before);
        // Sequential coordinates: the second start is in the text the
        // first edit left.
        let edits = [
            Edit {
                start_byte: 9,
                start_point: (0, 9),
                removed: "",
                inserted: "\"x\"",
            },
            Edit {
                start_byte: 25,
                start_point: (1, 9),
                removed: "",
                inserted: "\"x\"",
            },
        ];
        highlighter.apply_edits(&edits, after);
        let fresh = Highlighter::new(Some(&path), true, after);
        let range = 0..after.len() as u32;
        assert_eq!(
            highlighter.highlights(after, range.clone()),
            fresh.highlights(after, range)
        );
        assert_eq!(
            span(
                &highlighter.highlights(after, 0..after.len() as u32),
                "\"x\"2",
                after
            )
            .scope,
            Scope::String
        );
    }

    #[test]
    fn rust_destaca_comentario_string_numero_tipo_e_palavra_chave() {
        let source = "// oi\nfn main() {\n    let x: i32 = 1;\n    let s = \"a\";\n}\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.rs")), true, source);
        let spans = highlighter.highlights(source, 0..source.len() as u32);

        assert_eq!(span(&spans, "// oi", source).scope, Scope::Comment);
        assert_eq!(span(&spans, "fn", source).scope, Scope::Keyword);
        assert_eq!(span(&spans, "i32", source).scope, Scope::Type);
        assert_eq!(span(&spans, "1;", source).scope, Scope::Number);
        assert_eq!(span(&spans, "\"a\"", source).scope, Scope::String);
        assert_eq!(span(&spans, ";", source).scope, Scope::Punctuation);
    }

    #[test]
    fn rust_sem_destaque_pra_identificador_comum() {
        let source = "fn main() {\n    let minha_variavel = 1;\n}\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.rs")), true, source);
        let spans = highlighter.highlights(source, 0..source.len() as u32);

        let start = source.find("minha_variavel").unwrap() as u32;
        assert!(!spans.iter().any(|s| s.start_byte == start));
    }

    #[test]
    fn toml_destaca_comentario_string_numero_e_booleano() {
        let source = "# comentario\nnome = \"nas\"\nidade = 1\nativo = true\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.toml")), true, source);
        let spans = highlighter.highlights(source, 0..source.len() as u32);

        assert_eq!(span(&spans, "# comentario", source).scope, Scope::Comment);
        assert_eq!(span(&spans, "\"nas\"", source).scope, Scope::String);
        assert_eq!(span(&spans, "1\n", source).scope, Scope::Number);
        assert_eq!(span(&spans, "true", source).scope, Scope::Constant);
    }

    fn marked(file: &str, source: &str, scope: Scope) -> Vec<String> {
        Highlighter::new(Some(&PathBuf::from(file)), true, source)
            .highlights(source, 0..source.len() as u32)
            .iter()
            .filter(|span| span.scope == scope)
            .map(|span| source[span.start_byte as usize..span.end_byte as usize].to_string())
            .collect()
    }

    #[test]
    fn a_name_is_a_definition_only_where_it_is_defined() {
        let source = "struct Pair<T>(T);\ntrait Show { type Out; fn show(&self); }\n\
                      enum Way { Up }\ntype Alias = Pair<u8>;\n\
                      macro_rules! twice { () => {} }\n\
                      fn make() -> Pair<u8> { make(); Pair(Way::Up) }\n";
        assert_eq!(
            marked("a.rs", source, Scope::Definition),
            [
                "Pair", "Show", "Out", "show", "Way", "Alias", "twice", "make"
            ]
        );
        // Used, they are types, constructors too; a call is plain code.
        assert_eq!(
            marked("a.rs", source, Scope::Type),
            [
                "T", "T", "Up", "Pair", "u8", "Pair", "u8", "Pair", "Way", "Up"
            ]
        );
    }

    #[test]
    fn a_constant_is_told_by_its_capitals_or_where_it_is_declared() {
        let source = "const MAX_LEN: usize = 3;\nstatic s: u8 = 1;\n\
                      fn f<const N: usize>() { if MAX_LEN > N { X } }\n";
        assert_eq!(
            marked("a.rs", source, Scope::Constant),
            ["MAX_LEN", "s", "N", "MAX_LEN"]
        );
    }

    #[test]
    fn self_and_operators_are_told_apart_from_the_code() {
        let source = "/// a / b\nfn f(&self) -> u8 { self.x += 1; !self.y? }\n";
        assert_eq!(marked("a.rs", source, Scope::Builtin), ["self"; 3]);
        assert_eq!(
            marked("a.rs", source, Scope::Operator),
            ["&", "->", "+=", "!", "?"]
        );
        assert_eq!(marked("a.toml", "a = 1\n", Scope::Operator), ["="]);
    }

    /// Whatever draws them takes the one that covers each piece.
    #[test]
    fn the_spans_never_overlap() {
        for (file, source) in [
            ("highlight.rs", include_str!("highlight.rs")),
            ("Cargo.toml", include_str!("../Cargo.toml")),
        ] {
            let spans = Highlighter::new(Some(&PathBuf::from(file)), true, source)
                .highlights(source, 0..source.len() as u32);
            assert!(!spans.is_empty());
            for pair in spans.windows(2) {
                assert!(pair[0].end_byte <= pair[1].start_byte, "{file}: {pair:?}");
            }
        }
    }

    /// Brackets are punctuation, but not inside a string or a comment,
    /// and `<` only around types.
    #[test]
    fn punctuation_is_only_punctuation() {
        let marked = |file: &str, source: &str| -> String {
            Highlighter::new(Some(&PathBuf::from(file)), true, source)
                .highlights(source, 0..source.len() as u32)
                .iter()
                .filter(|span| span.scope == Scope::Punctuation)
                .map(|span| &source[span.start_byte as usize..span.end_byte as usize])
                .collect()
        };
        assert_eq!(marked("a.rs", "#[test]\nfn f() {}\n"), "#[](){}");
        let source = "// (a)\nfn f(v: Vec<u8>) { g(\"[;]\", 1 < 2); }\n";
        assert_eq!(marked("a.rs", source), "(:<>){(,);}");
        assert_eq!(marked("a.toml", "[t] # [\na.b = [1, 2]\n"), "[].[,]");
    }

    #[test]
    fn extensao_desconhecida_nao_destaca_nada() {
        let source = "qualquer coisa aqui\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.txt")), true, source);
        assert!(
            highlighter
                .highlights(source, 0..source.len() as u32)
                .is_empty()
        );
    }

    #[test]
    fn syntax_desligado_nao_destaca_nem_rust() {
        let source = "// oi\nfn main() {}\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.rs")), false, source);
        assert!(
            highlighter
                .highlights(source, 0..source.len() as u32)
                .is_empty()
        );
    }

    #[test]
    fn so_destaca_dentro_do_intervalo_de_bytes_pedido() {
        let source = "// primeiro\n// segundo\n// terceiro\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.rs")), true, source);
        let terceiro_start = source.find("// terceiro").unwrap() as u32;

        let spans = highlighter.highlights(source, terceiro_start..source.len() as u32);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].start_byte, terceiro_start);
    }

    #[test]
    fn parse_incremental_reflete_uma_edicao_sem_reparsear_do_zero() {
        let before = "fn main() {\n    let x = 1;\n}\n";
        let mut highlighter = Highlighter::new(Some(&PathBuf::from("a.rs")), true, before);

        // Troca "1" por "99" — mesma técnica de `describe_transaction`
        // (ae-text): posição + texto removido + texto inserido.
        let start_byte = before.find('1').unwrap() as u32;
        let after = "fn main() {\n    let x = 99;\n}\n";
        let edit = Edit {
            start_byte,
            start_point: (1, 12),
            removed: "1",
            inserted: "99",
        };
        highlighter.apply_edit(&edit, after);

        let spans = highlighter.highlights(after, 0..after.len() as u32);
        let numero = span(&spans, "99", after);
        assert_eq!(numero.scope, Scope::Number);
        assert_eq!(numero.end_byte, start_byte + 2);
    }

    #[test]
    fn markdown_titulo_codigo_e_link() {
        let source =
            "# Título\n\nTexto com `codigo` e [um link](https://exemplo).\n\n```\nbloco\n```\n";
        let highlighter = Highlighter::new(Some(&PathBuf::from("a.md")), true, source);
        let spans = highlighter.highlights(source, 0..source.len() as u32);

        assert_eq!(span(&spans, "# Título", source).scope, Scope::Heading);
        assert_eq!(span(&spans, "`codigo`", source).scope, Scope::Code);
        assert_eq!(
            span(&spans, "[um link](https://exemplo)", source).scope,
            Scope::Link
        );
        assert_eq!(span(&spans, "bloco", source).scope, Scope::Code);
    }

    /// Typing one key in the middle of a Rust file of `lines` lines,
    /// then highlighting the screen around it: how many times the
    /// file was parsed from nothing, and the spans the screen got.
    fn one_key_in_a_file_of(lines: usize) -> (usize, Vec<HighlightSpan>) {
        let mut source = String::new();
        for i in 0..lines {
            source.push_str(&format!("fn f{i:05}() {{ let x = {i:05}; }}\n"));
        }
        let mut highlighter = Highlighter::new(Some(&PathBuf::from("big.rs")), true, &source);
        let middle = lines / 2;
        let line_start = source.find(&format!("fn f{middle:05}()")).unwrap();
        let prefix = format!("fn f{middle:05}() {{ let x = ");
        let edit_at = (line_start + prefix.len()) as u32;
        let mut after = source.clone();
        after.insert(edit_at as usize, '9');

        take_full_parses();
        highlighter.apply_edit(
            &Edit {
                start_byte: edit_at,
                start_point: (middle as u32, prefix.len() as u32),
                removed: "",
                inserted: "9",
            },
            &after,
        );
        // Only the screen, never the whole file: 60 lines before.
        let visible_start = source.find(&format!("fn f{:05}()", middle - 30)).unwrap() as u32;
        let visible_end = visible_start + 4096;
        let spans = highlighter.highlights(&after, visible_start..visible_end);
        (take_full_parses(), spans)
    }

    #[test]
    fn one_key_in_a_5000_line_file_parses_and_highlights_only_what_it_must() {
        // Roadmap item 2: "no lag typing in a 5,000-line file". Counted,
        // not timed: a count doesn't change when the machine is busy.
        // The key reparses from the tree it had, never from nothing,
        // and the screen gets the same spans in a 500- or 5,000-line
        // file.
        let (full_parses, spans) = one_key_in_a_file_of(5_000);
        assert_eq!(full_parses, 0, "the key reparses incrementally");
        let (_, small) = one_key_in_a_file_of(500);
        assert!(!spans.is_empty());
        assert_eq!(
            spans.len(),
            small.len(),
            "the screen's spans, not the file's"
        );
    }

    /// Gerador determinístico (xorshift32, sem a crate `rand` — o
    /// projeto não a usa em nenhum outro lugar) pra uma seed fixa,
    /// como a revisão do PR #47 pediu pro teste abaixo.
    struct Xorshift32(u32);

    impl Xorshift32 {
        fn next_u32(&mut self) -> u32 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.0 = x;
            x
        }

        /// Um número em `0..n` (`0` se `n` for `0`).
        fn below(&mut self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                (self.next_u32() as usize) % n
            }
        }
    }

    #[test]
    fn incremental_e_identico_a_um_parse_do_zero_apos_cada_edicao_de_uma_sequencia_aleatoria() {
        // Revisão do PR #47, item 3: a cada passo de uma sequência de
        // edições aleatórias (seed fixa), o destaque incremental
        // precisa ficar idêntico ao de um `Highlighter` novo sobre o
        // mesmo texto — nunca só "parece certo".
        const INSERTABLE: &[char] = &[
            'a', 'b', 'c', '1', '2', ' ', '\n', '"', '/', '(', ')', '{', '}', ';', '_',
        ];
        let path = PathBuf::from("a.rs");
        let mut rng = Xorshift32(0xC0FFEE);
        let mut source = String::from("fn main() {\n    let x = 1;\n}\n");
        let mut highlighter = Highlighter::new(Some(&path), true, &source);

        for step in 0..200 {
            let char_len = source.chars().count();
            let from = rng.below(char_len + 1);
            let remove = rng.below((char_len - from).min(4) + 1);
            let to = from + remove;
            let removed: String = source.chars().skip(from).take(remove).collect();
            let inserted: String = (0..rng.below(4))
                .map(|_| INSERTABLE[rng.below(INSERTABLE.len())])
                .collect();

            let byte_of_char = |text: &str, idx: usize| {
                text.char_indices()
                    .nth(idx)
                    .map(|(byte, _)| byte)
                    .unwrap_or(text.len())
            };
            let start_byte = byte_of_char(&source, from) as u32;
            let to_byte = byte_of_char(&source, to);
            let prefix = &source[..start_byte as usize];
            let row = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
            let col = match prefix.rfind('\n') {
                Some(newline_byte) => (start_byte as usize - newline_byte - 1) as u32,
                None => start_byte,
            };

            let mut new_source = String::with_capacity(source.len());
            new_source.push_str(&source[..start_byte as usize]);
            new_source.push_str(&inserted);
            new_source.push_str(&source[to_byte..]);

            highlighter.apply_edit(
                &Edit {
                    start_byte,
                    start_point: (row, col),
                    removed: &removed,
                    inserted: &inserted,
                },
                &new_source,
            );
            source = new_source;

            let incremental = highlighter.highlights(&source, 0..source.len() as u32);
            let fresh = Highlighter::new(Some(&path), true, &source)
                .highlights(&source, 0..source.len() as u32);
            assert_eq!(
                incremental, fresh,
                "passo {step}: destaque incremental divergiu de um parse do zero — \
                 texto atual: {source:?}"
            );
        }
    }
}

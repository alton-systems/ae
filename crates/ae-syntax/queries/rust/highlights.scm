; Destaque de sintaxe do ae (docs/decisions/0010-destaque-de-sintaxe.md) —
; curada à mão, bem mais curta que o `highlights.scm` que o próprio
; `tree-sitter-rust` empacota: o tema padrão só distingue comentário/
; palavra-chave/string/número/constante/tipo/pontuação (o resto fica
; na cor normal do texto), então as centenas de padrões de função,
; variável, construtor etc. que o arquivo oficial tem não têm pra onde
; apontar aqui — adicioná-los seria destaque que o tema nunca usa.
;
; Escrita do zero pra este crate, nunca uma cópia do arquivo acima —
; mas os nomes de nó/token abaixo (ex. `integer_literal`,
; `boolean_literal`, a lista de palavras-chave) foram conferidos
; contra ele pra garantir que correspondem à gramática embutida.
; Esse arquivo de referência vem do pacote `tree-sitter-rust` 0.24.2
; (https://crates.io/crates/tree-sitter-rust), licenciado MIT
; (Copyright (c) 2017 Maxim Sokolov) — a mesma gramática que este
; crate já embute (ver `src/rust.rs`).

; When two patterns capture the same node, the first one here wins.

(line_comment) @comment
(block_comment) @comment

(string_literal) @string
(raw_string_literal) @string
(char_literal) @string

(integer_literal) @number
(float_literal) @number
(boolean_literal) @constant

(function_item name: (identifier) @definition)
(function_signature_item name: (identifier) @definition)
(macro_definition name: (identifier) @definition)
(struct_item name: (type_identifier) @definition)
(enum_item name: (type_identifier) @definition)
(union_item name: (type_identifier) @definition)
(trait_item name: (type_identifier) @definition)
(type_item name: (type_identifier) @definition)
(associated_type name: (type_identifier) @definition)

(const_item name: (identifier) @constant)
(static_item name: (identifier) @constant)
(const_parameter name: (identifier) @constant)
; By convention, a name in capitals is a constant, and one that only
; starts with a capital is a type or a constructor (`Some`, a variant).
((identifier) @constant (#match? @constant "^[A-Z][A-Z0-9_]+$"))
((identifier) @type (#match? @type "^[A-Z]"))

(self) @builtin

(type_identifier) @type
(primitive_type) @type

(mutable_specifier) @keyword
(crate) @keyword
(super) @keyword

[
  "as"
  "async"
  "await"
  "break"
  "const"
  "continue"
  "default"
  "dyn"
  "else"
  "enum"
  "extern"
  "fn"
  "for"
  "gen"
  "if"
  "impl"
  "in"
  "let"
  "loop"
  "macro_rules!"
  "match"
  "mod"
  "move"
  "pub"
  "raw"
  "ref"
  "return"
  "static"
  "struct"
  "trait"
  "type"
  "union"
  "unsafe"
  "use"
  "where"
  "while"
  "yield"
] @keyword

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
  "::"
  ":"
  "."
  ","
  ";"
  "#"
] @punctuation

(type_arguments ["<" ">"] @punctuation)
(type_parameters ["<" ">"] @punctuation)

[
  "=" "==" "!=" "<" ">" "<=" ">="
  "+" "-" "*" "/" "%" "&" "|" "^" "!" "<<" ">>" "&&" "||"
  "+=" "-=" "*=" "/=" "%=" "&=" "|=" "^=" "<<=" ">>="
  "->" "=>" ".." "..=" "..." "?" "@"
] @operator

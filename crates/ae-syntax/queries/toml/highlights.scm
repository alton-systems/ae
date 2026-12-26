; Mesma régua do query de Rust (ver highlights.scm, pasta rust/): só
; os escopos que o tema padrão realmente distingue.
;
; Escrita do zero pra este crate, nunca uma cópia do `highlights.scm`
; que o pacote `tree-sitter-toml-ng` 0.7.0 empacota
; (https://crates.io/crates/tree-sitter-toml-ng, licenciado MIT) —
; só conferido contra ele pra confirmar os nomes de nó abaixo
; (`comment`, `string`, `integer`, `float`, `boolean`).

(comment) @comment
(string) @string
(integer) @number
(float) @number
(boolean) @constant

["[" "]" "[[" "]]" "{" "}" "." ","] @punctuation

"=" @operator

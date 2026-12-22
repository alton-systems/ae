// SPDX-License-Identifier: MPL-2.0

//! Finding an expression in source text, for an editor that evaluates
//! "the expression at the cursor". Reads only enough to know where
//! lists open and close: strings and comments are skipped, nothing is
//! compiled.

/// The innermost list (`(...)` or `[...]`) around byte `at`, with the
/// quote or `#` written right before it; if `at` is in no list, the
/// list that ends right before `at` (a cursor just after it, as Emacs's
/// `C-x C-e` reads), or the word or string at `at`. A byte range of `source`. `None` when there
/// is nothing there, or the list around `at` isn't closed.
pub fn expression_at(source: &str, at: usize) -> Option<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut open: Vec<usize> = Vec::new();
    let mut just_before = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let end = string_end(bytes, i);
                if open.is_empty() && i <= at && at < end {
                    return Some((i, end));
                }
                i = end;
                continue;
            }
            b';' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'#' if bytes.get(i + 1) == Some(&b'|') => {
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'|' && bytes.get(i + 1) == Some(&b'#')) {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'(' | b'[' => open.push(i),
            b')' | b']' => {
                if let Some(start) = open.pop() {
                    if start <= at && at <= i {
                        return Some((with_prefix(bytes, start), i + 1));
                    }
                    if i + 1 == at && open.is_empty() {
                        just_before = Some((with_prefix(bytes, start), i + 1));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if open.iter().any(|start| *start <= at) {
        return None;
    }
    just_before.or_else(|| word_at(bytes, at))
}

/// Each expression at the top level of `source`, in order, as byte
/// ranges: lists (with their quote), words and strings, with the
/// comments and blank space between them left out. An unclosed list
/// runs to the end: reading it says what is wrong.
pub fn expressions(source: &str) -> Vec<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'#' && bytes.get(i + 1) == Some(&b'|') {
            i = block_comment_end(bytes, i);
        } else {
            let end = expression_end(bytes, i);
            found.push((i, end));
            i = end;
        }
    }
    found
}

/// Just after the `|#` that closes the block comment at `start`, or the
/// end of the text.
fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    while i < bytes.len() && !(bytes[i] == b'|' && bytes.get(i + 1) == Some(&b'#')) {
        i += 1;
    }
    (i + 2).min(bytes.len())
}

/// Where the expression starting at `start` ends.
fn expression_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    // A quote or a vector's `#` belongs to what follows it.
    while i < bytes.len() && matches!(bytes[i], b'\'' | b'#' | b'`' | b',' | b'@') {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'"') => string_end(bytes, i),
        Some(b'(' | b'[') => {
            let mut depth = 0usize;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i = string_end(bytes, i);
                        continue;
                    }
                    b';' => {
                        while i < bytes.len() && bytes[i] != b'\n' {
                            i += 1;
                        }
                        continue;
                    }
                    b'#' if bytes.get(i + 1) == Some(&b'|') => {
                        i = block_comment_end(bytes, i);
                        continue;
                    }
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            bytes.len()
        }
        _ => {
            let mut end = i.max(start + 1);
            while end < bytes.len() && !is_delimiter(bytes[end]) {
                end += 1;
            }
            end
        }
    }
}

/// Where the string starting at `start` (its opening quote) ends: just
/// after its closing quote, or the end of the text.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// A list's start, with what is written right before it and belongs to
/// it: a quote (`'(1 2)`) or the `#` of a vector (`#(1 2)`).
fn with_prefix(bytes: &[u8], start: usize) -> usize {
    let mut start = start;
    while start > 0 && matches!(bytes[start - 1], b'\'' | b'#') {
        start -= 1;
    }
    start
}

fn is_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'(' | b')' | b'[' | b']' | b'"' | b';')
}

/// The word at `at` (or just before it, when `at` is right after one),
/// quote included.
fn word_at(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let mut at = at.min(bytes.len());
    if (at == bytes.len() || is_delimiter(bytes[at])) && at > 0 && !is_delimiter(bytes[at - 1]) {
        at -= 1;
    }
    if at >= bytes.len() || is_delimiter(bytes[at]) {
        return None;
    }
    let mut start = at;
    while start > 0 && !is_delimiter(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < bytes.len() && !is_delimiter(bytes[end]) {
        end += 1;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expression at the `‸` in `marked`, as text.
    fn at(marked: &str) -> Option<String> {
        let at = marked.find('‸').unwrap();
        let source = marked.replacen('‸', "", 1);
        expression_at(&source, at).map(|(s, e)| source[s..e].to_string())
    }

    #[test]
    fn the_innermost_list_around_the_cursor() {
        assert_eq!(at("(+ 1 (* ‸2 3))").as_deref(), Some("(* 2 3)"));
        assert_eq!(at("(+ 1 ‸(* 2 3))").as_deref(), Some("(* 2 3)"));
        assert_eq!(at("(+ 1 (* 2 3)‸)").as_deref(), Some("(+ 1 (* 2 3))"));
        assert_eq!(at("‸(+ 1 2)").as_deref(), Some("(+ 1 2)"));
        assert_eq!(at("(+ 1 2‸)").as_deref(), Some("(+ 1 2)"));
        assert_eq!(at("(let [x 1] ‸x)").as_deref(), Some("(let [x 1] x)"));
    }

    #[test]
    fn just_after_a_list_that_list() {
        assert_eq!(at("(+ 1 2)‸").as_deref(), Some("(+ 1 2)"));
        assert_eq!(at("(a) '(+ 1 2)‸\n").as_deref(), Some("'(+ 1 2)"));
    }

    #[test]
    fn a_quote_or_a_vector_mark_comes_with_its_list() {
        assert_eq!(at("(car '(1 ‸2))").as_deref(), Some("'(1 2)"));
        assert_eq!(at("#(1 ‸2)").as_deref(), Some("#(1 2)"));
    }

    #[test]
    fn strings_and_comments_hide_their_parentheses() {
        assert_eq!(at("(f \")(\" ‸x)").as_deref(), Some("(f \")(\" x)"));
        assert_eq!(at("(f ; )\n ‸x)").as_deref(), Some("(f ; )\n x)"));
        assert_eq!(at("(f #| ) |# ‸x)").as_deref(), Some("(f #| ) |# x)"));
        assert_eq!(at("(f \"a\\\")\" ‸x)").as_deref(), Some("(f \"a\\\")\" x)"));
    }

    #[test]
    fn outside_any_list_a_word_or_a_string() {
        assert_eq!(at("(define x 1)\nx‸").as_deref(), Some("x"));
        assert_eq!(at("‸answer").as_deref(), Some("answer"));
        assert_eq!(at("'sy‸m").as_deref(), Some("'sym"));
        assert_eq!(at("\"a ‸b\"").as_deref(), Some("\"a b\""));
        assert_eq!(at("1 ‸  2"), None);
        assert_eq!(at("‸"), None);
    }

    #[test]
    fn the_expressions_at_the_top_level_in_order() {
        let source = "(define x 1) ; one\n'(a b) \"s\" x #| no |# [1 2]\n(+ 1";
        let found: Vec<_> = expressions(source)
            .into_iter()
            .map(|(s, e)| &source[s..e])
            .collect();
        assert_eq!(
            found,
            ["(define x 1)", "'(a b)", "\"s\"", "x", "[1 2]", "(+ 1"]
        );
        assert!(expressions(" ; nothing\n ").is_empty());
        assert_eq!(expressions(")"), [(0, 1)]);
    }

    #[test]
    fn an_unclosed_list_is_nothing() {
        assert_eq!(at("(+ 1 ‸2"), None);
    }
}

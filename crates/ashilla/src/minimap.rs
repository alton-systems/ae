// SPDX-License-Identifier: MPL-2.0

//! The realistic call for question 3, the same as in steel-spike and
//! luau-spike: a minimap where each output character stands for 2 columns by 4
//! lines, as a Braille pattern (U+2800 + dot bits). A dot is on when
//! its source character is not whitespace.

/// Bit for the dot at (`dx`, `dy`) inside a 2x4 Braille cell.
const DOT: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

/// The minimap in Rust: one string per block of four lines.
pub fn minimap(lines: &[String]) -> Vec<String> {
    let mut rows = Vec::with_capacity(lines.len().div_ceil(4));
    for block in lines.chunks(4) {
        let width = block.iter().map(|l| l.len()).max().unwrap_or(0);
        let mut bits = vec![0u32; width.div_ceil(2)];
        for (dy, line) in block.iter().enumerate() {
            for (x, b) in line.bytes().enumerate() {
                if !b.is_ascii_whitespace() {
                    bits[x / 2] |= DOT[x % 2][dy];
                }
            }
        }
        rows.push(
            bits.into_iter()
                .map(|b| char::from_u32(0x2800 + b).unwrap())
                .collect(),
        );
    }
    rows
}

/// The same minimap in Ashilla. `lines` is a vector of
/// strings; the result is a list of strings.
pub const LISP_MINIMAP: &str = r#"
(define dots (vector 1 2 4 64 8 16 32 128))

(define (line-bits! bits line dy)
  (let ((n (string-length line)))
    (let loop ((x 0))
      (when (< x n)
        (let ((b (string-ref line x)))
          (unless (or (= b 32) (= b 9))
            (let ((cell (quotient x 2)))
              (vector-set! bits cell
                           (bit-or (vector-ref bits cell)
                                   (vector-ref dots (+ (* (remainder x 2) 4) dy)))))))
        (loop (+ x 1))))))

(define (minimap lines)
  (let ((n (vector-length lines)))
    (let rows ((start 0) (acc '()))
      (if (>= start n)
          (reverse acc)
          (let* ((stop (min n (+ start 4)))
                 (width (let widest ((i start) (best 0))
                          (if (= i stop)
                              best
                              (widest (+ i 1)
                                      (max best (string-length (vector-ref lines i)))))))
                 (bits (make-vector (quotient (+ width 1) 2) 0)))
            (let fill ((i start))
              (when (< i stop)
                (line-bits! bits (vector-ref lines i) (- i start))
                (fill (+ i 1))))
            (let braille ((c 0))
              (when (< c (vector-length bits))
                (vector-set! bits c (+ 10240 (vector-ref bits c)))
                (braille (+ c 1))))
            (rows stop (cons (codes->string bits) acc)))))))
"#;

/// Deterministic code-like text: the same generator as steel-spike, so
/// both spikes measure the same 10,000 lines.
pub fn sample_text(n: usize) -> Vec<String> {
    let words = [
        "let", "fn", "match", "value", "self", "return", "Some(x)", "=>", "{", "}", "if", "else",
        "buffer", "cursor", "range", "0..n", ";", "push", "len()", "&mut",
    ];
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    (0..n)
        .map(|_| {
            let indent = (next() % 6) as usize * 4;
            let count = (next() % 12) as usize;
            let mut line = " ".repeat(indent);
            for i in 0..count {
                if i > 0 {
                    line.push(' ');
                }
                line.push_str(words[(next() % words.len() as u64) as usize]);
            }
            line
        })
        .collect()
}

//! The realistic call for question 3: a minimap of a text, each output
//! character standing for a block of 2 columns by 4 lines, drawn as a
//! Braille pattern (U+2800 + dot bits). A dot is on when its source
//! character is not whitespace.
//!
//! The same algorithm exists in Rust ([`minimap`]) and in Steel
//! ([`STEEL_MINIMAP`]); the benchmark checks they agree.

/// Bit for the dot at (`dx`, `dy`) inside a 2x4 Braille cell.
const DOT: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

/// The minimap in Rust: one string per block of four lines.
pub fn minimap(lines: &[String]) -> Vec<String> {
    let mut rows = Vec::with_capacity(lines.len().div_ceil(4));
    for block in lines.chunks(4) {
        let width = block.iter().map(|l| l.len()).max().unwrap_or(0);
        let cells = width.div_ceil(2);
        let mut bits = vec![0u32; cells];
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

/// The same minimap in Steel, using only the pure primitives a light
/// package gets. `lines` is a vector of strings (ASCII, as the
/// generated text is).
pub const STEEL_MINIMAP: &str = r#"
(define dot-bits (vector 1 2 4 64 8 16 32 128))

(define (dot dx dy) (vector-ref dot-bits (+ (* dx 4) dy)))

(define (blank? c) (or (char=? c #\space) (char=? c #\tab)))

(define (block-width lines start end)
  (let loop ([i start] [w 0])
    (if (>= i end) w
        (loop (+ i 1) (max w (string-length (vector-ref lines i)))))))

(define (mark-line! bits line dy)
  (let loop ([cs (string->list line)] [x 0])
    (unless (null? cs)
      (unless (blank? (car cs))
        (let ([cell (quotient x 2)])
          (vector-set! bits cell
                       (bitwise-ior (vector-ref bits cell) (dot (remainder x 2) dy)))))
      (loop (cdr cs) (+ x 1)))))

(define (block->string lines start end)
  (let* ([w (block-width lines start end)]
         [bits (make-vector (quotient (+ w 1) 2) 0)])
    (let loop ([i start])
      (when (< i end)
        (mark-line! bits (vector-ref lines i) (- i start))
        (loop (+ i 1))))
    (list->string
      (map (lambda (b) (integer->char (+ 10240 b))) (mutable-vector->list bits)))))

(define (minimap lines)
  (let ([n (vector-length lines)])
    (let loop ([start 0] [acc '()])
      (if (>= start n)
          (reverse acc)
          (loop (+ start 4)
                (cons (block->string lines start (min n (+ start 4))) acc))))))
"#;

/// Deterministic code-like text: `n` lines of varying indentation and
/// length, between 0 and about 90 columns.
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

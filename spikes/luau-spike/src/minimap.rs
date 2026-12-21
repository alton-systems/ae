//! The realistic call for question 3, the same as in steel-spike: a
//! minimap where each output character stands for 2 columns by 4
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

/// The same minimap in Luau. `lines` is an array of strings.
pub const LUAU_MINIMAP: &str = r#"
local DOT = {1, 2, 4, 64, 8, 16, 32, 128}

function minimap(lines)
  local n = #lines
  local rows = table.create((n + 3) // 4)
  for start = 1, n, 4 do
    local stop = math.min(n, start + 3)
    local w = 0
    for i = start, stop do
      w = math.max(w, #lines[i])
    end
    local cells = (w + 1) // 2
    local bits = table.create(cells, 0)
    for i = start, stop do
      local line = lines[i]
      local dy = i - start
      for x = 1, #line do
        local b = string.byte(line, x)
        if b ~= 32 and b ~= 9 then
          local x0 = x - 1
          local cell = x0 // 2 + 1
          bits[cell] = bit32.bor(bits[cell], DOT[(x0 % 2) * 4 + dy + 1])
        end
      end
    end
    local out = table.create(cells)
    for c = 1, cells do
      out[c] = utf8.char(0x2800 + bits[c])
    end
    rows[#rows + 1] = table.concat(out)
  end
  return rows
end
"#;

/// The same minimap in Fennel. The chunk returns the function.
pub const FENNEL_MINIMAP: &str = r#"
(local dot [1 2 4 64 8 16 32 128])

(fn minimap [lines]
  (let [n (length lines)
        rows []]
    (for [start 1 n 4]
      (let [stop (math.min n (+ start 3))]
        (var w 0)
        (for [i start stop]
          (set w (math.max w (length (. lines i)))))
        (let [cells (math.floor (/ (+ w 1) 2))
              bits []]
          (for [c 1 cells] (tset bits c 0))
          (for [i start stop]
            (let [line (. lines i)
                  dy (- i start)]
              (for [x 1 (length line)]
                (let [b (string.byte line x)]
                  (when (and (not= b 32) (not= b 9))
                    (let [x0 (- x 1)
                          cell (+ (math.floor (/ x0 2)) 1)]
                      (tset bits cell
                            (bit32.bor (. bits cell)
                                       (. dot (+ (* (% x0 2) 4) dy 1))))))))))
          (let [out []]
            (for [c 1 cells]
              (tset out c (utf8.char (+ 10240 (. bits c)))))
            (table.insert rows (table.concat out))))))
    rows))

minimap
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

// SPDX-License-Identifier: MPL-2.0

//! A fuzz run that fits in `cargo test`: generated source, from random
//! bytes and from random sequences of the language's own tokens, read,
//! compiled and run with small budgets. Nothing may panic; everything
//! must come back as a value or an error, and the engine must keep
//! working. The libFuzzer targets in `fuzz/` run the same entry points
//! for as long as one likes.

use ashilla::{Data, Error, Host, Limits, Package, read_only};

struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const TOKENS: &[&str] = &[
    "(",
    "(",
    "(",
    ")",
    ")",
    ")",
    "[",
    "]",
    "'",
    ".",
    "#(",
    "\"s\"",
    "\"\\\"",
    "0",
    "1",
    "-1",
    "9223372036854775807",
    "#t",
    "#f",
    "x",
    "f",
    "l",
    "...",
    "_",
    "quote",
    "if",
    "define",
    "set!",
    "lambda",
    "let",
    "let*",
    "letrec",
    "begin",
    "cond",
    "else",
    "and",
    "or",
    "when",
    "unless",
    "define-syntax",
    "syntax-rules",
    "try",
    "car",
    "cdr",
    "cons",
    "list",
    "apply",
    "map",
    "vector",
    "make-vector",
    "vector-set!",
    "make-map",
    "map-set!",
    "string-append",
    "codes->string",
    "eval-in",
    "raise",
    "error",
    "read-file",
    "narrow",
    "caps",
    "state",
    "repr",
    "equal?",
    "+",
    "*",
    "quotient",
    ";",
    "\n",
    " ",
];

const ATOMS: &[&str] = &[
    "0",
    "1",
    "-1",
    "9223372036854775807",
    "#t",
    "#f",
    "\"s\"",
    "'x",
    "'()",
    "x",
    "f",
    "l",
    "caps",
    "state",
    "car",
    "cdr",
    "cons",
    "list",
    "apply",
    "map",
    "vector",
    "make-vector",
    "vector-set!",
    "vector-ref",
    "make-map",
    "map-set!",
    "map-ref",
    "string-append",
    "codes->string",
    "eval-in",
    "raise",
    "error",
    "read-file",
    "narrow",
    "repr",
    "equal?",
    "+",
    "*",
    "quotient",
    "length",
    "reverse",
    "((lambda (f) (f f)) (lambda (f) (f f)))",
    "(let l ((v '())) (l (cons v v)))",
];
const HEADS: &[&str] = &[
    "if",
    "define",
    "set!",
    "lambda",
    "let",
    "let*",
    "letrec",
    "begin",
    "cond",
    "and",
    "or",
    "when",
    "unless",
    "try",
    "quote",
    "define-syntax",
    "syntax-rules",
    "else",
    "...",
    "_",
];

/// A balanced form: mostly well formed, so it reaches the compiler and
/// the VM.
fn form(g: &mut Gen, depth: usize) -> String {
    if depth == 0 || g.below(3) == 0 {
        return ATOMS[g.below(ATOMS.len())].to_string();
    }
    let head = if g.below(2) == 0 {
        HEADS[g.below(HEADS.len())].to_string()
    } else {
        form(g, depth - 1)
    };
    let args: Vec<String> = (0..g.below(4)).map(|_| form(g, depth - 1)).collect();
    format!("({head} {})", args.join(" "))
}

#[derive(Default, Debug)]
struct Outcomes {
    ok: usize,
    syntax: usize,
    compile: usize,
    raised: usize,
    limits: usize,
    host: usize,
}

fn run_one(p: &mut Package, src: &str, seen: &mut Outcomes) {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = read_only(src);
        p.run(src)
    }));
    match r {
        Err(_) => panic!("panicked on {src:?}"),
        Ok(Ok(_)) => seen.ok += 1,
        Ok(Err(Error::Syntax(_))) => seen.syntax += 1,
        Ok(Err(Error::Compile(_))) => seen.compile += 1,
        Ok(Err(Error::Raised(_))) => seen.raised += 1,
        Ok(Err(Error::OutOfFuel | Error::OutOfMemory | Error::Interrupted)) => seen.limits += 1,
        Ok(Err(Error::Host(_))) => seen.host += 1,
        Ok(Err(Error::Internal(e))) => panic!("internal error {e} on {src:?}"),
    }
}

#[test]
fn generated_source_never_panics() {
    let host = Host::new(std::env::temp_dir());
    let limits = Limits {
        memory: 1 << 20,
        fuel: 200_000,
    };
    let mut p = Package::load_granted("fuzz", &[], vec![], "", &host, limits).unwrap();
    let mut g = Gen(0x5eed);
    let cases = if cfg!(debug_assertions) {
        3_000
    } else {
        30_000
    };
    let mut seen = Outcomes::default();
    for _ in 0..cases {
        let n = 1 + g.below(40);
        let src: String = match g.below(4) {
            0 => {
                let bytes: Vec<u8> = (0..n).map(|_| g.next() as u8).collect();
                String::from_utf8_lossy(&bytes).into_owned()
            }
            1 => (0..n)
                .map(|_| TOKENS[g.below(TOKENS.len())])
                .collect::<Vec<_>>()
                .join(" "),
            _ => (0..1 + g.below(3))
                .map(|_| form(&mut g, 5))
                .collect::<Vec<_>>()
                .join(" "),
        };
        run_one(&mut p, &src, &mut seen);
    }
    println!("{seen:?}");
    // Generated forms reach the compiler and the VM, not only the reader.
    assert!(
        seen.ok > cases / 50 && seen.raised > cases / 20 && seen.limits > 0,
        "{seen:?}"
    );
    // The generated code may have redefined anything in its module;
    // a reload starts the module over.
    p.reload("(define (two) (+ 1 1))").unwrap();
    assert_eq!(p.call("two", &[]), Ok(Data::Int(2)));
    assert!(p.memory_used() <= 1 << 20);
}

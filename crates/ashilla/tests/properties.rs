// SPDX-License-Identifier: MPL-2.0

//! Property tests, with a small deterministic generator of their own
//! (the spike takes no dependencies). Each property runs on a few
//! hundred generated cases; a failure prints the case and its seed.

use ashilla::{DEFAULT_LIMITS, Data, Error, Host, Limits, Package};

/// xorshift64*: deterministic, good enough to generate cases.
struct Gen(u64);

impl Gen {
    fn new(seed: u64) -> Gen {
        Gen(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn int(&mut self) -> i64 {
        match self.below(4) {
            0 => self.below(10) as i64,
            1 => self.below(2000) as i64 - 1000,
            2 => [i64::MAX, i64::MIN, i64::MAX - 1, i64::MIN + 1][self.below(4) as usize],
            _ => self.next() as i64,
        }
    }
    fn string(&mut self) -> String {
        let pieces = [
            "a", "Z", " ", "\"", "\\", "\n", "\t", "é", "λ", "⠿", "(", ")", ";", "#", "'",
        ];
        (0..self.below(8))
            .map(|_| pieces[self.below(pieces.len() as u64) as usize])
            .collect()
    }
    fn symbol(&mut self) -> String {
        let first = ["a", "b", "x", "foo", "list", "λ", "set!", "<=?", "->"];
        let rest = ["", "1", "-x", "?", "*", "/"];
        format!(
            "{}{}",
            first[self.below(first.len() as u64) as usize],
            rest[self.below(rest.len() as u64) as usize]
        )
    }
    /// Plain data that can be written as a literal.
    fn literal(&mut self, depth: u32) -> Data {
        let leaf = depth == 0 || self.below(3) == 0;
        match if leaf {
            self.below(5)
        } else {
            5 + self.below(2)
        } {
            0 => Data::Nil,
            1 => Data::Bool(self.below(2) == 0),
            2 => Data::Int(self.int()),
            3 => Data::Str(self.string()),
            4 => Data::Sym(self.symbol()),
            5 => Data::List(
                (0..self.below(5))
                    .map(|_| self.literal(depth - 1))
                    .collect(),
            ),
            _ => Data::Vector(
                (0..self.below(5))
                    .map(|_| self.literal(depth - 1))
                    .collect(),
            ),
        }
    }
    /// Plain data, maps included.
    fn data(&mut self, depth: u32) -> Data {
        if depth > 0 && self.below(4) == 0 {
            let mut keys: Vec<Data> = (0..self.below(5))
                .map(|_| match self.below(3) {
                    0 => Data::Int(self.int()),
                    1 => Data::Str(self.string()),
                    _ => Data::Sym(self.symbol()),
                })
                .collect();
            keys.sort_by_key(|k| format!("{k:?}"));
            keys.dedup();
            return Data::Map(
                keys.into_iter()
                    .map(|k| (k, self.data(depth - 1)))
                    .collect(),
            );
        }
        match self.literal(depth) {
            Data::List(_) if depth > 0 => {
                Data::List((0..self.below(4)).map(|_| self.data(depth - 1)).collect())
            }
            other => other,
        }
    }
}

fn write(d: &Data, out: &mut String) {
    match d {
        Data::Nil => out.push_str("()"),
        Data::Bool(b) => out.push_str(if *b { "#t" } else { "#f" }),
        Data::Int(n) => out.push_str(&n.to_string()),
        Data::Sym(s) => out.push_str(s),
        Data::Str(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Data::List(xs) | Data::Vector(xs) => {
            out.push_str(if matches!(d, Data::Vector(_)) {
                "#("
            } else {
                "("
            });
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write(x, out);
            }
            out.push(')');
        }
        _ => unreachable!("not a literal"),
    }
}

/// Maps with their entries in a canonical order, and the empty list as
/// `Nil`, which is how it comes back.
fn normal(d: Data) -> Data {
    match d {
        Data::List(xs) if xs.is_empty() => Data::Nil,
        Data::List(xs) => Data::List(xs.into_iter().map(normal).collect()),
        Data::Vector(xs) => Data::Vector(xs.into_iter().map(normal).collect()),
        Data::Map(entries) => {
            let mut entries: Vec<(Data, Data)> = entries
                .into_iter()
                .map(|(k, v)| (normal(k), normal(v)))
                .collect();
            entries.sort_by_key(|(k, _)| format!("{k:?}"));
            Data::Map(entries)
        }
        other => other,
    }
}

fn package(source: &str) -> Package {
    Package::load("prop", &[], source, &Host::new(std::env::temp_dir())).unwrap()
}

const CASES: u64 = 300;

#[test]
fn reading_a_written_literal_gives_it_back() {
    let mut p = package("");
    for seed in 0..CASES {
        let d = Gen::new(seed).literal(4);
        let mut src = String::from("'");
        write(&d, &mut src);
        assert_eq!(
            p.run(&src).map(normal),
            Ok(normal(d.clone())),
            "seed {seed}: {src}"
        );
    }
}

#[test]
fn data_crosses_into_a_package_and_back_unchanged() {
    let mut p = package("(define (identity x) x) (define (copy x) (car (list x)))");
    for seed in 0..CASES {
        let d = Gen::new(seed).data(4);
        for f in ["identity", "copy"] {
            let got = p.call(f, std::slice::from_ref(&d)).map(normal);
            assert_eq!(got, Ok(normal(d.clone())), "seed {seed}");
        }
    }
}

#[derive(Debug)]
enum Expr {
    Int(i64),
    Op(&'static str, Vec<Expr>),
}

fn expr(g: &mut Gen, depth: u32) -> Expr {
    if depth == 0 || g.below(3) == 0 {
        return Expr::Int(g.int());
    }
    let ops = [
        "+",
        "-",
        "*",
        "quotient",
        "remainder",
        "modulo",
        "min",
        "max",
    ];
    let op = ops[g.below(ops.len() as u64) as usize];
    let n = match op {
        "quotient" | "remainder" | "modulo" => 2,
        "-" | "min" | "max" => 1 + g.below(3) as usize,
        _ => g.below(4) as usize,
    };
    Expr::Op(op, (0..n).map(|_| expr(g, depth - 1)).collect())
}

fn source(e: &Expr) -> String {
    match e {
        Expr::Int(n) => n.to_string(),
        Expr::Op(op, args) => format!(
            "({op} {})",
            args.iter().map(source).collect::<Vec<_>>().join(" ")
        ),
    }
}

/// Rust's answer, `None` where the VM must raise an error.
fn eval(e: &Expr) -> Option<i64> {
    match e {
        Expr::Int(n) => Some(*n),
        Expr::Op(op, args) => {
            let xs = args.iter().map(eval).collect::<Option<Vec<i64>>>()?;
            match *op {
                "+" => xs.iter().try_fold(0i64, |a, b| a.checked_add(*b)),
                "*" => xs.iter().try_fold(1i64, |a, b| a.checked_mul(*b)),
                "-" if xs.len() == 1 => xs[0].checked_neg(),
                "-" => xs[0].checked_sub(xs[1..].iter().try_fold(0i64, |a, b| a.checked_add(*b))?),
                "quotient" => xs[0].checked_div(xs[1]),
                "remainder" => xs[0].checked_rem(xs[1]),
                "modulo" => {
                    let r = xs[0].checked_rem(xs[1])?;
                    Some(if r != 0 && ((r < 0) != (xs[1] < 0)) {
                        r + xs[1]
                    } else {
                        r
                    })
                }
                "min" => xs.iter().copied().min(),
                "max" => xs.iter().copied().max(),
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn arithmetic_matches_rust() {
    let mut p = package("");
    for seed in 0..CASES {
        let e = expr(&mut Gen::new(seed), 4);
        let src = source(&e);
        match (eval(&e), p.run(&src)) {
            (Some(n), Ok(Data::Int(m))) => assert_eq!(n, m, "seed {seed}: {src}"),
            (None, Err(Error::Raised(_))) => {}
            (want, got) => panic!("seed {seed}: {src}: Rust {want:?}, VM {got:?}"),
        }
    }
}

#[test]
fn list_operations_match_rust() {
    let mut p = package(
        "(define (check l)
           (list (reverse l) (length l) (append l l) (vector->list (list->vector l))
                 (fold + 0 l) (map (lambda (x) (* 2 x)) l) (filter (lambda (x) (> x 0)) l)
                 (equal? (reverse (reverse l)) l)))",
    );
    for seed in 0..CASES {
        let mut g = Gen::new(seed);
        let xs: Vec<i64> = (0..g.below(20))
            .map(|_| g.below(200) as i64 - 100)
            .collect();
        let list = |v: &[i64]| Data::List(v.iter().map(|x| Data::Int(*x)).collect());
        let mut reversed = xs.clone();
        reversed.reverse();
        let want = Data::List(vec![
            list(&reversed),
            Data::Int(xs.len() as i64),
            list(&[xs.clone(), xs.clone()].concat()),
            list(&xs),
            Data::Int(xs.iter().sum()),
            list(&xs.iter().map(|x| 2 * x).collect::<Vec<_>>()),
            list(&xs.iter().copied().filter(|x| *x > 0).collect::<Vec<_>>()),
            Data::Bool(true),
        ]);
        assert_eq!(
            p.call("check", &[list(&xs)]).map(normal),
            Ok(normal(want)),
            "seed {seed}"
        );
    }
}

/// A random program over eight registers that builds pairs, vectors and
/// maps, shares them and ties them into cycles, then drops some.
fn heap_program(g: &mut Gen) -> String {
    let mut ops = Vec::new();
    for _ in 0..40 {
        let (i, j, k) = (g.below(8), g.below(8), g.below(8));
        ops.push(match g.below(6) {
            0 => format!("(vector-set! r {i} (make-vector {} (vector-ref r {j})))", 1 + g.below(4)),
            1 => format!("(vector-set! r {i} (cons (vector-ref r {j}) (vector-ref r {k})))"),
            2 => format!(
                "(let ((m (make-map))) (map-set! m 'a (vector-ref r {j})) (map-set! m {k} m) (vector-set! r {i} m))"
            ),
            3 => format!("(let ((x (vector-ref r {i}))) (when (vector? x) (vector-set! x 0 (vector-ref r {j}))))"),
            4 => format!("(vector-set! r {i} {k})"),
            _ => format!("(vector-set! r {i} (list (vector-ref r {j}) (vector-ref r {i})))"),
        });
    }
    format!(
        "(let ((r (make-vector 8 0))) {} (map-set! state 'kept r) (repr r))",
        ops.join(" ")
    )
}

#[test]
fn the_collector_keeps_everything_reachable() {
    // The same program, collected at every instruction that allocated
    // and with the collector left to its threshold, gives the same
    // result, and leaves the same number of live objects.
    for seed in 0..CASES / 3 {
        let program = heap_program(&mut Gen::new(seed));
        let mut results = Vec::new();
        for stress in [false, true] {
            let mut p = package("");
            p.gc_stress(stress);
            let got = p
                .run(&program)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            p.collect_garbage();
            results.push((got, p.objects()));
        }
        assert_eq!(results[0], results[1], "seed {seed}: {program}");
    }
}

#[test]
fn memory_never_goes_over_the_budget() {
    let host = Host::new(std::env::temp_dir());
    for seed in 0..CASES / 3 {
        let limits = Limits {
            memory: 64 << 10,
            ..DEFAULT_LIMITS
        };
        let mut p = Package::load_granted("small", &[], vec![], "", &host, limits).unwrap();
        let program = heap_program(&mut Gen::new(seed));
        let _ = p.run(&format!(
            "(let loop ((i 0)) (when (< i 20) {program} (loop (+ i 1))))"
        ));
        assert!(
            p.memory_used() <= 64 << 10,
            "seed {seed}: {}",
            p.memory_used()
        );
        assert_eq!(p.run("(+ 1 1)"), Ok(Data::Int(2)), "seed {seed}");
        drop(p);
    }
}

#[test]
fn tail_calls_hold_at_random_depths() {
    let mut p = package(ashilla::tail_calls::MUTUAL);
    for seed in 0..30 {
        let n = Gen::new(seed).below(200_000) as i64;
        assert_eq!(
            p.call("even?", &[Data::Int(n)]),
            Ok(Data::Bool(n % 2 == 0)),
            "seed {seed}"
        );
    }
    p.collect_garbage();
    assert!(p.memory_used() < 1 << 20);
}

#[test]
fn macros_are_hygienic_whatever_the_user_binds() {
    let mut p = package(
        "(define-syntax my-or (syntax-rules () ((_) #f) ((_ e) e) ((_ e r ...) (let ((t e)) (if t t (my-or r ...))))))
         (define-syntax swap! (syntax-rules () ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))",
    );
    // The template's own names, and syntax keywords, as the user's
    // variables. (Binding the macro's name itself would shadow the
    // macro, as it should.)
    let names = ["t", "tmp", "if", "let", "set!", "x", "y", "loop"];
    for seed in 0..CASES {
        let mut g = Gen::new(seed);
        let (a, b) = (names[g.below(4) as usize + 4], names[g.below(8) as usize]);
        if a == b {
            continue;
        }
        let (va, vb) = (g.below(100) as i64, g.below(100) as i64);
        let src = format!(
            "(let (({a} {va}) ({b} {vb})) (list (my-or #f {a}) (begin (swap! {a} {a}) {a})))"
        );
        let got = p.run(&src);
        assert_eq!(
            got,
            Ok(Data::List(vec![Data::Int(va), Data::Int(va)])),
            "seed {seed}: {src}"
        );
    }
}

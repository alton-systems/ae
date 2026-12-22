// SPDX-License-Identifier: MPL-2.0

//! The language core: reader, special forms, closures, data, macros.

use ashilla::{Data, Error, Host, Package};

fn package() -> Package {
    Package::load("lang", &[], "", &Host::new(std::env::temp_dir())).unwrap()
}

fn eval(p: &mut Package, src: &str) -> Data {
    p.run(src).unwrap_or_else(|e| panic!("{src}: {e}"))
}

fn int(p: &mut Package, src: &str) -> i64 {
    eval(p, src)
        .as_int()
        .unwrap_or_else(|| panic!("{src}: not an int"))
}

#[test]
fn arithmetic_and_comparison() {
    let mut p = package();
    assert_eq!(int(&mut p, "(+ 1 2 3)"), 6);
    assert_eq!(int(&mut p, "(- 10 4 3)"), 3);
    assert_eq!(int(&mut p, "(- 5)"), -5);
    assert_eq!(int(&mut p, "(* 2 3 4)"), 24);
    assert_eq!(int(&mut p, "(quotient 17 5)"), 3);
    assert_eq!(int(&mut p, "(remainder -7 2)"), -1);
    assert_eq!(int(&mut p, "(modulo -7 2)"), 1);
    assert_eq!(eval(&mut p, "(< 1 2 3)"), Data::Bool(true));
    assert_eq!(eval(&mut p, "(< 1 3 2)"), Data::Bool(false));
    assert!(
        matches!(p.run("(+ 9223372036854775807 1)"), Err(Error::Raised(e)) if e.contains("overflow"))
    );
    assert!(
        matches!(p.run("(quotient 1 0)"), Err(Error::Raised(e)) if e.contains("division by zero"))
    );
}

#[test]
fn special_forms() {
    let mut p = package();
    assert_eq!(int(&mut p, "(if #f 1 2)"), 2);
    assert_eq!(int(&mut p, "(let ((x 2) (y 3)) (* x y))"), 6);
    assert_eq!(int(&mut p, "(let* ((x 2) (y (+ x 1))) (* x y))"), 6);
    assert_eq!(
        eval(
            &mut p,
            "(letrec ((ev? (lambda (n) (if (= n 0) #t (od? (- n 1))))) (od? (lambda (n) (if (= n 0) #f (ev? (- n 1)))))) (ev? 10))"
        ),
        Data::Bool(true)
    );
    assert_eq!(
        eval(&mut p, "(cond ((= 1 2) 'a) ((= 1 1) 'b) (else 'c))"),
        Data::Sym("b".into())
    );
    assert_eq!(int(&mut p, "(cond (#f 1) (7))"), 7);
    assert_eq!(eval(&mut p, "(and 1 #f 3)"), Data::Bool(false));
    assert_eq!(int(&mut p, "(and 1 2 3)"), 3);
    assert_eq!(int(&mut p, "(or #f 4)"), 4);
    assert_eq!(int(&mut p, "(begin 1 2 3)"), 3);
    assert_eq!(int(&mut p, "(when #t 1 2)"), 2);
    assert_eq!(eval(&mut p, "(unless #t 1)"), Data::Unspecified);
    // A dotted pair doesn't cross to the host as data; its written form does.
    assert_eq!(
        eval(&mut p, "(repr '(a (b . c) #(1 \"s\")))"),
        Data::str("(a (b . c) #(1 \"s\"))")
    );
}

#[test]
fn closures_capture_their_environment() {
    let mut p = package();
    eval(
        &mut p,
        "(define (counter) (let ((n 0)) (lambda () (set! n (+ n 1)) n)))",
    );
    eval(&mut p, "(define c (counter))");
    assert_eq!(int(&mut p, "(begin (c) (c) (c))"), 3);
    assert_eq!(int(&mut p, "(let ((d (counter))) (d))"), 1);
    assert_eq!(int(&mut p, "(c)"), 4);
    // Internal defines, and a rest parameter.
    assert_eq!(
        int(
            &mut p,
            "((lambda (a . rest) (define (sq x) (* x x)) (+ (sq a) (length rest))) 3 'x 'y)"
        ),
        11
    );
    assert_eq!(int(&mut p, "(apply + 1 2 '(3 4))"), 10);
}

#[test]
fn captured_variables_are_shared_and_outlive_their_call() {
    // Variables live in the stack while their function runs; a closure
    // reaches one through an upvalue, closed when the function returns.
    let mut p = package();
    // Two closures over one variable see each other's `set!`, during
    // the call and after it.
    eval(
        &mut p,
        "(define (pair-of) (let ((n 0)) (list (lambda () (set! n (+ n 1)) n) (lambda () n))))",
    );
    eval(&mut p, "(define both (pair-of))");
    assert_eq!(
        int(
            &mut p,
            "(begin ((car both)) ((car both)) ((car (cdr both))))"
        ),
        2
    );
    // A variable two functions out, captured through the one between.
    assert_eq!(
        int(
            &mut p,
            "((((lambda (x) (lambda (y) (lambda (z) (+ x y z)))) 1) 2) 3)"
        ),
        6
    );
    // The function's own `set!` after the closure was made is seen.
    assert_eq!(
        int(
            &mut p,
            "(let ((x 1)) (let ((f (lambda () x))) (set! x 2) (f)))"
        ),
        2
    );
    // Each call gets its own variables: closures from a loop keep the
    // value of their own iteration.
    assert_eq!(
        eval(
            &mut p,
            "(map (lambda (f) (f)) (let loop ((i 0) (acc '())) (if (= i 3) acc (loop (+ i 1) (cons (lambda () i) acc)))))"
        ),
        Data::List(vec![Data::Int(2), Data::Int(1), Data::Int(0)])
    );
    // A tail call closes the caller's captured variables before it
    // reuses the caller's place on the stack.
    eval(
        &mut p,
        "(define (keep n) (let ((f (lambda () n))) (finish f (* n 10))))
         (define (finish f m) (+ (f) m))",
    );
    assert_eq!(int(&mut p, "(keep 4)"), 44);
    // So does an error caught by `try`, which unwinds past them.
    assert_eq!(
        int(
            &mut p,
            "(let ((saved #f))
               (try (let ((v 7)) (set! saved (lambda () v)) (error \"out\")) (lambda (e) 0))
               (saved))"
        ),
        7
    );
    // And an error that ends the call: what escaped into `state`
    // still works in the next one.
    assert!(
        p.run("(let ((v 9)) (map-set! state 'g (lambda () v)) (error \"out\"))")
            .is_err()
    );
    assert_eq!(int(&mut p, "((map-ref state 'g))"), 9);
}

#[test]
fn data_structures() {
    let mut p = package();
    assert_eq!(int(&mut p, "(length (append '(1 2) '(3) '()))"), 3);
    assert_eq!(
        eval(&mut p, "(reverse '(1 2 3))"),
        Data::List(vec![Data::Int(3), Data::Int(2), Data::Int(1)])
    );
    assert_eq!(
        eval(&mut p, "(map (lambda (x) (* x x)) '(1 2 3))"),
        Data::List(vec![Data::Int(1), Data::Int(4), Data::Int(9)])
    );
    assert_eq!(int(&mut p, "(fold + 0 '(1 2 3 4))"), 10);
    assert_eq!(
        eval(&mut p, "(filter (lambda (x) (> x 1)) '(1 2 3))"),
        Data::List(vec![Data::Int(2), Data::Int(3)])
    );
    assert_eq!(
        int(
            &mut p,
            "(let ((v (make-vector 3 0))) (vector-set! v 1 5) (vector-ref v 1))"
        ),
        5
    );
    assert_eq!(
        eval(
            &mut p,
            "(let ((m (make-map))) (map-set! m 'a 1) (map-set! m \"b\" 2) (list (map-ref m 'a) (map-ref m \"b\") (map-ref m 'c 0) (map-count m)))"
        ),
        Data::List(vec![Data::Int(1), Data::Int(2), Data::Int(0), Data::Int(2)])
    );
    assert_eq!(
        eval(&mut p, "(string-append \"ab\" \"cd\")"),
        Data::str("abcd")
    );
    assert_eq!(eval(&mut p, "(substring \"hello\" 1 3)"), Data::str("el"));
    assert_eq!(
        eval(&mut p, "(codes->string (vector 104 233 10240))"),
        Data::str("hé\u{2800}")
    );
    assert_eq!(
        eval(&mut p, "(equal? '(1 #(2 \"x\")) (list 1 (vector 2 \"x\")))"),
        Data::Bool(true)
    );
    assert_eq!(eval(&mut p, "(eq? \"x\" \"x\")"), Data::Bool(false));
    assert_eq!(
        eval(&mut p, "(repr '(1 \"a\" b #(#t)))"),
        Data::str("(1 \"a\" b #(#t))")
    );
}

#[test]
fn errors_can_be_caught_with_try() {
    let mut p = package();
    assert_eq!(
        eval(&mut p, "(try (car 5) (lambda (e) 'caught))"),
        Data::Sym("caught".into())
    );
    assert_eq!(
        eval(&mut p, "(try (error \"boom\" 1) (lambda (e) e))"),
        Data::str("boom 1")
    );
    assert_eq!(int(&mut p, "(try (raise 42) (lambda (e) e))"), 42);
    assert_eq!(int(&mut p, "(+ 1 (try (raise 1) (lambda (e) (+ e 1))))"), 3);
    assert_eq!(
        int(
            &mut p,
            "(try (try (raise 1) (lambda (e) (raise (+ e 10)))) (lambda (e) e))"
        ),
        11
    );
    let err = p.run("(raise 'oops)").unwrap_err();
    assert_eq!(err, Error::Raised("oops".into()));
}

#[test]
fn hygienic_macros() {
    let mut p = package();
    eval(
        &mut p,
        "(define-syntax my-or (syntax-rules () ((_) #f) ((_ e) e) ((_ e r ...) (let ((t e)) (if t t (my-or r ...))))))
         (define-syntax swap! (syntax-rules () ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))
         (define-syntax while (syntax-rules () ((_ c body ...) (let lp () (when c body ... (lp))))))",
    );
    // The template's `t` doesn't capture the user's `t`.
    assert_eq!(int(&mut p, "(let ((t 5)) (my-or #f t))"), 5);
    // The user's `if` doesn't capture the template's `if`.
    assert_eq!(
        int(
            &mut p,
            "(let ((if (lambda (a b c) 'shadowed))) (my-or #f 7))"
        ),
        7
    );
    assert_eq!(
        eval(
            &mut p,
            "(let ((tmp 1) (other 2)) (swap! tmp other) (list tmp other))"
        ),
        Data::List(vec![Data::Int(2), Data::Int(1)])
    );
    assert_eq!(
        int(
            &mut p,
            "(let ((i 0) (s 0)) (while (< i 5) (set! s (+ s i)) (set! i (+ i 1))) s)"
        ),
        10
    );
    // A template's free names mean what they meant where the macro was
    // defined, the chunk's `state` included, whatever the use site binds.
    eval(
        &mut p,
        "(define-syntax remember (syntax-rules () ((_ k v) (map-set! state 'k v))))",
    );
    eval(
        &mut p,
        "(let ((state 'shadowed) (map-set! 0)) (remember answer 42))",
    );
    assert_eq!(int(&mut p, "(map-ref state 'answer)"), 42);
    // Quoted template symbols come out as plain symbols.
    eval(
        &mut p,
        "(define-syntax name-of (syntax-rules () ((_ x) 'x)))",
    );
    assert_eq!(eval(&mut p, "(name-of hello)"), Data::Sym("hello".into()));
}

#[test]
fn syntax_errors_are_errors() {
    let mut p = package();
    for bad in [
        "(",
        ")",
        "(1 . )",
        "\"abc",
        "#q",
        "(. 1)",
        "99999999999999999999",
        "#(1 . 2)",
    ] {
        assert!(
            matches!(p.run(bad), Err(Error::Syntax(_))),
            "{bad}: {:?}",
            p.run(bad)
        );
    }
    for bad in [
        "()",
        "(if)",
        "(lambda)",
        "(define)",
        "(set! car 1)",
        "(1 . 2)",
        "(let ((1 2)) 1)",
        "else",
    ] {
        assert!(
            matches!(p.run(bad), Err(Error::Compile(_))),
            "{bad}: {:?}",
            p.run(bad)
        );
    }
    assert_eq!(int(&mut p, "(+ 1 1)"), 2);
}

#[test]
fn inline_operators_behave_like_the_procedures() {
    // `(+ a b)` and its kin run inline when they name the base's
    // procedure; everything else goes through the procedure itself.
    let mut p = package();
    eval(
        &mut p,
        "(define (add a b) (+ a b)) (define (less a b) (< a b))",
    );
    assert_eq!(int(&mut p, "(add 2 3)"), 5);
    for (code, error) in [
        ("(add 9223372036854775807 1)", "+: integer overflow"),
        ("(add 1 \"x\")", "+: expected an integer"),
        ("(quotient 1 0)", "quotient"),
        ("(less 1 'a)", "<: expected an integer"),
    ] {
        let err = p.run(code).unwrap_err().to_string();
        assert!(err.contains(error), "{code}: {err}");
    }
    // A local `+` is the local, a module's `+` replaces the base's even
    // for code compiled before it, and a macro's `+` is the module's
    // whatever the use site binds.
    assert_eq!(int(&mut p, "(let ((+ *)) (+ 3 4))"), 12);
    eval(
        &mut p,
        "(define-syntax plus (syntax-rules () ((_ a b) (+ a b))))",
    );
    assert_eq!(int(&mut p, "(let ((+ *)) (plus 3 4))"), 7);
    eval(&mut p, "(define (+ a b) (* a b))");
    assert_eq!(int(&mut p, "(add 3 4)"), 12);
    assert_eq!(int(&mut p, "(plus 3 4)"), 12);
    // `caps` and `state` are never operators.
    assert_eq!(
        int(&mut p, "(let ((r (try (state 1 2) (lambda (e) 0)))) r)"),
        0
    );
}

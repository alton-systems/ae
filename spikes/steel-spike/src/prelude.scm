;; The light tier's prelude: a few derived forms and list helpers,
;; written over the pure primitives only. Steel's own prelude
;; (stdlib.scm) cannot be loaded here: it needs steel/meta, which
;; carries eval, Engine::new, eval-file, set-env-var! and file
;; emitters (docs/spikes/steel.md, question 1).

(define-syntax and
  (syntax-rules ()
    [(_) #t]
    [(_ e) e]
    [(_ e r ...) (if e (and r ...) #f)]))

(define-syntax or
  (syntax-rules ()
    [(_) #f]
    [(_ e) e]
    [(_ e r ...) (let ([t e]) (if t t (or r ...)))]))

(define-syntax when
  (syntax-rules ()
    [(_ c b ...) (if c (begin b ...) void)]))

(define-syntax unless
  (syntax-rules ()
    [(_ c b ...) (if c void (begin b ...))]))

(define-syntax let*
  (syntax-rules ()
    [(_ () b ...) (let () b ...)]
    [(_ ([x v] rest ...) b ...) (let ([x v]) (let* (rest ...) b ...))]))

(define-syntax cond
  (syntax-rules (else)
    [(_ [else e ...]) (begin e ...)]
    [(_ [c e ...] rest ...) (if c (begin e ...) (cond rest ...))]
    [(_) void]))

(define (map f xs)
  (let loop ([xs xs] [acc '()])
    (if (null? xs) (reverse acc) (loop (cdr xs) (cons (f (car xs)) acc)))))

(define (for-each f xs)
  (let loop ([xs xs])
    (unless (null? xs) (f (car xs)) (loop (cdr xs)))))

(define (max a b) (if (> a b) a b))
(define (min a b) (if (< a b) a b))

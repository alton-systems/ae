;; The base library's procedures written in the language itself. They
;; are compiled into every engine's base, so a package's definitions
;; can't change what they call.

(define (map f l)
  (let loop ((l l) (acc '()))
    (if (null? l)
        (reverse acc)
        (loop (cdr l) (cons (f (car l)) acc)))))

(define (for-each f l)
  (let loop ((l l))
    (unless (null? l)
      (f (car l))
      (loop (cdr l)))))

(define (filter keep? l)
  (let loop ((l l) (acc '()))
    (cond ((null? l) (reverse acc))
          ((keep? (car l)) (loop (cdr l) (cons (car l) acc)))
          (else (loop (cdr l) acc)))))

(define (fold f acc l)
  (if (null? l)
      acc
      (fold f (f acc (car l)) (cdr l))))

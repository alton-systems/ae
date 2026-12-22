// SPDX-License-Identifier: MPL-2.0

//! Tail calls, the same shapes as `luau-spike/src/tail_calls.rs`. Here
//! the compiler marks every call in tail position and the VM replaces
//! the frame, so none of them needs a rewrite.

/// Self tail recursion: `(count n 0)` is `n`.
pub const SELF_TAIL: &str = "
(define (count n acc)
  (if (= n 0) acc (count (- n 1) (+ acc 1))))
";

/// The same loop, written with a named let.
pub const NAMED_LET: &str = "
(define (count-loop n)
  (let loop ((i n) (acc 0))
    (if (= i 0) acc (loop (- i 1) (+ acc 1)))))
";

/// Mutual tail recursion: `(even? n)`.
pub const MUTUAL: &str = "
(define (even? n) (if (= n 0) #t (odd? (- n 1))))
(define (odd? n) (if (= n 0) #f (even? (- n 1))))
";

/// Mutual recursion through `cond`, `and`, `when` and `let`: every
/// tail position the compiler knows.
pub const MUTUAL_THROUGH_FORMS: &str = "
(define (ping n)
  (cond ((= n 0) 'ping)
        (else (let ((m (- n 1))) (and #t (pong m))))))
(define (pong n)
  (when #t (if (= n 0) 'pong (begin (ping (- n 1))))))
";

/// Not a tail call: the `+` waits for the result, so every level keeps
/// a frame, charged to the memory budget.
pub const NOT_TAIL: &str = "
(define (deep n) (if (= n 0) 0 (+ 1 (deep (- n 1)))))
";

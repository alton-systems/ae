//! Tail calls. Lua guarantees proper tail calls; Luau dropped them, so
//! a call in tail position still takes a stack frame, and Luau's call
//! depth limit (about 20,000 frames) turns deep tail recursion into a
//! "stack overflow" error. Fennel compiles a tail call to a Luau
//! `return f(...)` and has no way around this (its `tail!` only checks
//! that the call is in tail position).
//!
//! What a compiler targeting Luau would have to emit instead, by hand
//! here, to measure it (`tests/tail_calls.rs`, `benches/cost.rs`):
//!
//! - a self tail call becomes a loop that rebinds the parameters;
//! - mutual tail calls go through a trampoline, either one closure per
//!   step (a thunk) or a step that returns the next function and its
//!   argument, with no allocation.
//!
//! Each chunk returns one function of `n`.

/// Fennel: counts down by self tail recursion.
pub const FENNEL_SELF: &str = r#"
(fn count [n acc]
  (if (= n 0) acc (count (- n 1) (+ acc 1))))
(fn [n] (count n 0))
"#;

/// The same, with Fennel's `tail!`, which compiles to the same Luau.
pub const FENNEL_SELF_TAIL_BANG: &str = r#"
(fn count [n acc]
  (if (= n 0) acc (tail! (count (- n 1) (+ acc 1)))))
(fn [n] (count n 0))
"#;

/// What a compiler would emit for [`FENNEL_SELF`]: the tail call as a
/// loop.
pub const LUAU_SELF_AS_LOOP: &str = r#"
local function count(n, acc)
  while true do
    if n == 0 then return acc end
    n, acc = n - 1, acc + 1
  end
end
return function(n) return count(n, 0) end
"#;

/// Fennel: even? and odd? by mutual tail calls.
pub const FENNEL_MUTUAL: &str = r#"
(var odd? nil)
(fn even? [n] (if (= n 0) true (odd? (- n 1))))
(set odd? (fn [n] (if (= n 0) false (even? (- n 1)))))
even?
"#;

/// [`FENNEL_MUTUAL`] through a trampoline of thunks: each step returns
/// a closure for the next one.
pub const LUAU_MUTUAL_THUNKS: &str = r#"
local even, odd
even = function(n)
  if n == 0 then return true end
  return function() return odd(n - 1) end
end
odd = function(n)
  if n == 0 then return false end
  return function() return even(n - 1) end
end
return function(n)
  local r = even(n)
  while type(r) == "function" do r = r() end
  return r
end
"#;

/// [`FENNEL_MUTUAL`] through a trampoline without allocation: each
/// step returns the next function and its argument, or `nil` and the
/// result.
pub const LUAU_MUTUAL_STEPS: &str = r#"
local even, odd
even = function(n)
  if n == 0 then return nil, true end
  return odd, n - 1
end
odd = function(n)
  if n == 0 then return nil, false end
  return even, n - 1
end
return function(n)
  local f, x = even, n
  while f do f, x = f(x) end
  return x
end
"#;

/// Plain Luau, for the depth limit: `return f(n - 1)` is a tail call.
pub const LUAU_SELF: &str = r#"
local function count(n, acc)
  if n == 0 then return acc end
  return count(n - 1, acc + 1)
end
return function(n) return count(n, 0) end
"#;

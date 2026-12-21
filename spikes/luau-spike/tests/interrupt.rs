//! Question 2 on Luau: can a runaway package be interrupted?
//!
//! Ported from `spikes/steel-spike/tests/interrupt.rs`. Luau calls an
//! interrupt callback at safepoints (loop back-edges, function calls);
//! mlua's `set_interrupt_oneshot` gives a handle another thread can
//! arm, and `luau_spike::Interrupt` makes it sticky.
//! `Package::with_budget` arms it from a watchdog thread.

use std::time::Duration;

use luau_spike::{Effect, Host, Package, light_vm};
use mlua::Value;

/// Code that catches errors and goes on, in every way Luau offers. Each
/// inner loop is bounded (about a millisecond) and so is the outer
/// one, so where the interrupt doesn't hold, the call ends after a
/// second or so with "survived" instead of hanging the test.
const CATCHING: &str = r#"
local function busy() for i = 1, 1000000 do end end
function with_pcall()
  for n = 1, 300 do pcall(busy) end
  return "survived"
end
function with_xpcall()
  for n = 1, 300 do xpcall(busy, busy) end
  return "survived"
end
function with_coroutines()
  for n = 1, 300 do coroutine.resume(coroutine.create(busy)) end
  return "survived"
end
function with_nested_pcall()
  for n = 1, 300 do pcall(pcall, pcall, busy) end
  return "survived"
end
"#;

const RUNAWAY: &str = r#"
function spin() while true do end end
local function ping() return 1 end
function spin_calls() while true do ping() end end
function deep(n) return 1 + deep(n + 1) end
function answer() return 42 end
"#;

fn package() -> Package {
    Package::load("runaway", &[], RUNAWAY, &Host::new(std::env::temp_dir())).unwrap()
}

fn interrupted(result: &Result<Value, String>) -> bool {
    matches!(result, Err(e) if e.contains("interrupted by the host"))
}

#[test]
fn an_infinite_loop_is_interrupted_and_the_vm_survives() {
    let p = package();
    for f in ["spin", "spin_calls"] {
        let r = p.with_budget(Duration::from_millis(20), |p| p.call(f, ()));
        assert!(interrupted(&r.value), "{f}: {:?}", r.value);
        let latency = r.interrupt_latency.expect("the watchdog fired");
        assert!(latency < Duration::from_millis(50), "{f}: {latency:?}");
        assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
    }
}

#[test]
fn deep_recursion_hits_luau_stack_limit() {
    // Unlike Steel, Luau limits the stack: deep recursion is an error
    // ("stack overflow") long before memory runs out, with no budget.
    let p = package();
    let r = p.with_budget(Duration::from_secs(5), |p| p.call("deep", 0));
    assert!(
        matches!(&r.value, Err(e) if e.contains("stack overflow")),
        "{:?}",
        r.value
    );
    assert!(r.interrupt_latency.is_none());
    assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
}

#[test]
fn a_call_within_budget_is_not_interrupted() {
    let p = package();
    let r = p.with_budget(Duration::from_secs(5), |p| p.call("answer", ()));
    assert!(r.interrupt_latency.is_none());
    assert_eq!(r.value.unwrap(), Value::Integer(42));
    // A request that was never armed leaves the next call alone too.
    assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
}

#[test]
fn interrupting_one_package_leaves_the_other_running() {
    let dir = std::env::temp_dir().join(format!("luau-spike-int-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "hello").unwrap();
    let host = Host::new(&dir);
    let a = Package::load("a", &[], RUNAWAY, &host).unwrap();
    let b = Package::load(
        "b",
        &[Effect::FsRead],
        r#"local fs = (...).fs function note() return fs:read("note.txt") end"#,
        &host,
    )
    .unwrap();
    let r = a.with_budget(Duration::from_millis(20), |a| a.call("spin", ()));
    assert!(interrupted(&r.value));
    let note = b.call("note", ()).unwrap();
    assert_eq!(note.to_string().unwrap(), "hello");
}

#[test]
fn a_single_long_primitive_holds_the_interrupt_until_it_returns() {
    // As in Steel: the callback runs at safepoints in Luau code, not
    // inside a builtin. A 200 MB `string.rep` runs to the end. (The
    // memory limit is raised so the allocation is allowed.)
    let p = Package::load_with_limit(
        "big",
        &[],
        "function big() return #string.rep('a', 200000000) end function answer() return 42 end",
        &Host::new(std::env::temp_dir()),
        1 << 30,
    )
    .unwrap();
    let r = p.with_budget(Duration::from_millis(1), |p| p.call("big", ()));
    if let Some(latency) = r.interrupt_latency {
        assert!(r.elapsed >= latency);
    }
    assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
}

#[test]
fn a_runaway_that_catches_the_interrupt_is_still_stopped() {
    // The interrupt is sticky: every safepoint raises until the host
    // disarms it, so a handler that catches it hits it again on its
    // next back-edge or call.
    let p = Package::load("catching", &[], CATCHING, &Host::new(std::env::temp_dir())).unwrap();
    for f in [
        "with_pcall",
        "with_xpcall",
        "with_coroutines",
        "with_nested_pcall",
    ] {
        let r = p.with_budget(Duration::from_millis(20), |p| p.call(f, ()));
        assert!(
            matches!(&r.value, Err(e) if e.contains("interrupted by the host") || e.contains("error in error handling")),
            "{f}: {:?}",
            r.value
        );
        assert!(
            r.elapsed < Duration::from_millis(500),
            "{f}: {:?}",
            r.elapsed
        );
    }
    assert_eq!(
        p.run("return 1 + 1").unwrap(),
        Value::Integer(2),
        "the VM runs again once the host disarms"
    );
}

#[test]
fn control_a_one_shot_interrupt_can_be_caught_and_ignored() {
    // mlua's one-shot interrupt as it comes: it raises once, `pcall`
    // catches it, and the package runs on to the end.
    let lua = light_vm();
    lua.sandbox(true).unwrap();
    let handle =
        lua.set_interrupt_oneshot(|_| Err(mlua::Error::runtime("interrupted by the host")));
    lua.load(CATCHING).exec().unwrap();
    let arm = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        handle.arm();
    });
    let got: String = lua.load("return with_pcall()").eval().unwrap();
    arm.join().unwrap();
    assert_eq!(got, "survived");
}

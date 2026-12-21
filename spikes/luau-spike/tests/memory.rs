//! Question 2, memory, on Luau: each VM has its own memory limit
//! (mlua's allocator counts the VM's bytes and refuses past the limit),
//! so no counting global allocator is needed, unlike in steel-spike.

use luau_spike::{Host, Package};
use mlua::Value;

const LIMIT: usize = 64 << 20;

const HOGS: &str = r#"
function hoard()
  local v = {}
  while true do v[#v + 1] = string.rep("a", 100) .. #v end
end
-- 2^30 bytes: string.rep takes a 32-bit count, so 2^33 would wrap to an
-- empty string, not ask for memory.
function huge_string() return string.rep("x", 2^30) end
function huge_buffer() return buffer.create(2^40) end
function huge_table() return table.create(2^34) end
function answer() return 42 end
"#;

fn package() -> Package {
    Package::load_with_limit("hog", &[], HOGS, &Host::new(std::env::temp_dir()), LIMIT).unwrap()
}

fn out_of_memory(result: &Result<Value, String>) -> bool {
    matches!(result, Err(e) if e.contains("memory"))
}

#[test]
fn unbounded_allocation_stops_at_the_vm_limit() {
    let p = package();
    let r = p.call("hoard", ());
    assert!(out_of_memory(&r), "{r:?}");
    assert!(p.lua.used_memory() <= LIMIT);
    // The VM collects what the failed call left and runs again.
    p.lua.gc_collect().unwrap();
    assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
}

#[test]
fn a_huge_single_allocation_is_an_error_not_an_abort() {
    // In Steel, one 16 TiB request aborted the process
    // (steel-spike: a_huge_single_allocation_aborts_the_host). Luau
    // asks its allocator, mlua's refuses past the limit, and the
    // request becomes a Lua error.
    let p = package();
    for f in ["huge_string", "huge_buffer", "huge_table"] {
        let r = p.call(f, ());
        assert!(r.is_err(), "{f}: {r:?}");
    }
    assert_eq!(p.call("answer", ()).unwrap(), Value::Integer(42));
}

#[test]
fn one_vm_running_out_leaves_the_other_alone() {
    let host = Host::new(std::env::temp_dir());
    let a = Package::load_with_limit("a", &[], HOGS, &host, LIMIT).unwrap();
    let b = Package::load_with_limit("b", &[], HOGS, &host, LIMIT).unwrap();
    assert!(out_of_memory(&a.call("hoard", ())));
    assert_eq!(b.call("answer", ()).unwrap(), Value::Integer(42));
}

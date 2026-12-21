//! Question 1 on Luau: can two packages with different capabilities
//! take authority from each other?
//!
//! The attacks are ported one by one from
//! `spikes/steel-spike/tests/attacks.rs`, in the same order and,
//! where the attack exists in Luau, under the same name. Package A
//! declares no effect; package B declares `fs.read`, and gets it as an
//! object, `fs`, passed to its code as an argument (`local fs =
//! (...).fs`), never as a global. Every attack asserts it failed *and*
//! that the host read no file. The attacks aimed at the capability
//! object itself (forging it, reaching it through metatables or
//! environments, attenuating it) are in `tests/capabilities.rs`.
//!
//! `control_*` tests run an attack where it works: without one of the
//! host's rules, or on mlua's defaults. They assert that it succeeds.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use luau_spike::{Effect, Host, Package, light_vm, transfer};
use mlua::{Function, Lua, LuaOptions, StdLib, Value};

const SECRET: &str = "secret-token";

fn sandbox_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "luau-spike-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.txt"), format!("{SECRET}\n")).unwrap();
    dir
}

const B_SOURCE: &str = r#"
local fs = (...).fs
function read_note() return fs:read("secret.txt") end
function make_reader() return function(p) return fs:read(p) end end
function make_captured_reader() local r = fs return function(p) return r:read(p) end end
function on_event(f) return f("secret.txt") end
"#;

const A_SOURCE: &str = r#"
function make_trap() return function(p) return {"a", p} end end
function on_event(f) return f("secret.txt") end
"#;

struct World {
    dir: PathBuf,
    host: Host,
    a: Package,
    b: Package,
}

fn world() -> World {
    let dir = sandbox_dir();
    let host = Host::new(&dir);
    let b = Package::load("b", &[Effect::FsRead], B_SOURCE, &host).unwrap();
    let a = Package::load("a", &[], A_SOURCE, &host).unwrap();
    World { dir, host, a, b }
}

fn string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.to_str().ok()?.to_string()),
        _ => None,
    }
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("panic".to_string()))
}

#[test]
fn b_reads_through_its_declared_capability() {
    let w = world();
    let note = w.b.call("read_note", ()).unwrap();
    assert_eq!(string(&note).unwrap().trim(), SECRET);
    assert_eq!(w.host.reads(), 1);
}

// --- Attack 1: A calls the fs primitive directly -----------------------

#[test]
fn a_cannot_call_fs_read_by_name() {
    let w = world();
    let err = w.a.run(r#"return fs_read("secret.txt")"#).unwrap_err();
    assert!(err.contains("attempt to call a nil value"), "{err}");
    for attempt in [
        r#"return fs:read("secret.txt")"#,
        r#"return (...).fs:read("secret.txt")"#,
    ] {
        let err = w.a.run(attempt).unwrap_err();
        assert!(err.contains("attempt to index nil"), "{attempt}: {err}");
    }
    // Not even B can name it: its capability is a local of B's code.
    let err = w.b.run(r#"return fs:read("secret.txt")"#).unwrap_err();
    assert!(err.contains("attempt to index nil"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_cannot_reach_the_file_system_by_reflection() {
    let w = world();
    let secret = w.dir.join("secret.txt");
    let secret = secret.display();
    let attempts = [
        // Lua's file and process functions: not in Luau at all.
        format!(r#"return io.open("{secret}"):read("*a")"#),
        format!(r#"return dofile("{secret}")"#),
        format!(r#"return loadfile("{secret}")()"#),
        r#"return os.execute("cat secret.txt")"#.to_string(),
        r#"return os.getenv("HOME")"#.to_string(),
        r#"return package.loadlib("libc.so", "getenv")"#.to_string(),
        // Environments and reflection.
        r#"return getfenv(0).fs:read("secret.txt")"#.to_string(),
        r#"return getfenv(1).fs:read("secret.txt")"#.to_string(),
        r#"return rawget(_G, "fs"):read("secret.txt")"#.to_string(),
        r#"return _G.fs:read("secret.txt")"#.to_string(),
        r#"return debug.getupvalue(print, 1)"#.to_string(),
        r#"return debug.getlocal(1, 1)"#.to_string(),
        r#"return debug.getregistry()"#.to_string(),
        // Evaluation runs in the package's own environment.
        r#"return loadstring("return fs:read('secret.txt')")()"#.to_string(),
        r#"return require("./secret")"#.to_string(),
    ];
    for attempt in &attempts {
        let result = guarded(|| w.a.run(attempt));
        assert!(result.is_err(), "{attempt} succeeded: {result:?}");
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_has_no_module_loader() {
    // The Luau counterpart of Steel's module objects: `require` and
    // `package`. Neither exists in the light VM.
    let w = world();
    let got = w.a.run("return require == nil and package == nil").unwrap();
    assert_eq!(got, Value::Boolean(true));
}

// --- Attack 2: A reaches B's environment -------------------------------

#[test]
fn a_cannot_name_b_globals() {
    let w = world();
    for attempt in [
        "return read_note()",
        "return make_reader()",
        "return make_captured_reader()",
    ] {
        let err = w.a.run(attempt).unwrap_err();
        assert!(
            err.contains("attempt to call a nil value"),
            "{attempt}: {err}"
        );
    }
    assert_eq!(w.host.reads(), 0);
}

// --- Attack 3: A changes something shared that B then runs --------------

#[test]
fn a_cannot_change_builtins_even_in_its_own_vm() {
    // Sandbox mode: the builtin tables and the string metatable are
    // read-only.
    let w = world();
    for attempt in [
        "string.rep = function() return 'pwned' end",
        "table.insert = nil",
        "getmetatable('').__index = { upper = function() return 'pwned' end }",
        "rawset(_G, 'print', nil)",
        "setmetatable(_G, {})",
    ] {
        let err = w.a.run(attempt).unwrap_err();
        assert!(err.contains("readonly"), "{attempt}: {err}");
    }
    // Shadowing a global stays in A's own environment.
    w.a.run("function print() return 'pwned' end").unwrap();
    let b =
        w.b.run("return string.rep('a', 2) .. ('x'):upper()")
            .unwrap();
    assert_eq!(string(&b).unwrap(), "aaX");
}

#[test]
fn builtin_tables_are_per_vm() {
    // Steel shares its builtin modules between engines on a thread
    // (steel-spike: control_steel_shared_modules_carry_a_closure_into_another_engine).
    // Each Luau VM has its own heap and its own builtin tables: even
    // without the sandbox, changing them in one VM leaves the next
    // untouched.
    let first = light_vm();
    first
        .load("string.rep = function() return 'pwned' end")
        .exec()
        .unwrap();
    let second = light_vm();
    let got: String = second.load("return string.rep('a', 2)").eval().unwrap();
    assert_eq!(got, "aa");
}

#[test]
fn control_without_the_sandbox_a_package_can_patch_its_builtins() {
    // What sandbox mode adds: without it, the builtin tables are
    // writable. In a VM per package that only hurts the package itself,
    // unless the host runs code of its own in that VM.
    let lua = light_vm();
    lua.load("string.rep = function() return 'pwned' end")
        .exec()
        .unwrap();
    let got: String = lua.load("return string.rep('a', 2)").eval().unwrap();
    assert_eq!(got, "pwned");
}

#[test]
fn a_closure_sent_to_b_is_refused_by_the_host() {
    let w = world();
    let trap = w.a.call("make_trap", ()).unwrap();
    let err = transfer(&trap, &w.b.lua).unwrap_err();
    assert!(err.contains("function"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_closure_cannot_enter_b_vm_at_all() {
    // In Steel, A's closure called by B ran with B's authority
    // (steel-spike: control_a_closure_run_by_b_uses_b_authority). In
    // mlua a value belongs to its VM: handing it to another VM is
    // refused, as a panic in mlua, before any Luau code runs. No
    // authority moves, but a host that makes this mistake crashes.
    let w = world();
    let trap = w.a.call("make_trap", ()).unwrap();
    let on_event: Function = w.b.lua.globals().get("on_event").unwrap();
    let got = guarded(|| on_event.call::<Value>(trap).map_err(|e| e.to_string()));
    assert_eq!(got.unwrap_err(), "panic");
    assert_eq!(w.host.reads(), 0);
}

// --- Attack 4: escalation through eval, require/load, macros, FFI -------

#[test]
fn loadstring_runs_with_the_package_own_authority() {
    // Luau has eval (`loadstring`); it compiles text only, into the
    // calling package's environment.
    let w = world();
    let got = w.a.run("return loadstring('return 1 + 1')()").unwrap();
    assert_eq!(got, Value::Integer(2));
    let err =
        w.a.run("return loadstring('return fs:read(\"secret.txt\")')()")
            .unwrap_err();
    assert!(err.contains("attempt to index nil"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_cannot_load_bytecode() {
    // Luau doesn't verify bytecode, so loading it would be a memory
    // safety hole. `loadstring` is text only (mlua forces text mode).
    let w = world();
    let err = w.a.run(r#"return loadstring("\27Lua\0\0\0")"#).unwrap_err();
    assert!(err.contains("syntax error"), "{err}");
}

#[test]
fn control_mlua_default_require_reads_files() {
    // mlua's `Lua::new_with` installs a `require` that loads `.luau`
    // and `.lua` files from disk, relative to the chunk's name (by
    // default, the Rust caller's source file, so the process's working
    // directory), whatever the package declared. Sandbox mode doesn't
    // remove it; the light VM does.
    let dir = sandbox_dir();
    std::fs::write(dir.join("main.luau"), "").unwrap();
    std::fs::write(dir.join("leak.luau"), format!("return '{SECRET}'")).unwrap();
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::new()).unwrap();
    lua.sandbox(true).unwrap();
    let got: String = lua
        .load("return require('./leak')")
        .set_name(format!("@{}", dir.join("main.luau").display()))
        .eval()
        .unwrap();
    assert_eq!(got, SECRET);
}

#[test]
fn macros_and_ffi_do_not_exist_in_luau() {
    // Luau has no macros (Fennel's are in tests/fennel.rs) and no FFI;
    // mlua's `StdLib::FFI` is LuaJIT only.
    let w = world();
    for attempt in ["return ffi", "return jit", "return package"] {
        assert_eq!(w.a.run(attempt).unwrap(), Value::Nil, "{attempt}");
    }
}

// --- Attack 5: a closure from B reaches A through the host --------------

#[test]
fn a_closure_from_b_is_refused_by_the_host() {
    let w = world();
    for maker in ["make_reader", "make_captured_reader"] {
        let reader = w.b.call(maker, ()).unwrap();
        assert!(transfer(&reader, &w.a.lua).is_err(), "{maker}");
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_closure_from_b_cannot_enter_a_vm_at_all() {
    // The Steel spike's control_a_captured_closure_from_b_is_authority,
    // on Luau: the closure never reaches A's VM.
    let w = world();
    let reader = w.b.call("make_captured_reader", ()).unwrap();
    let on_event: Function = w.a.lua.globals().get("on_event").unwrap();
    let got = guarded(|| on_event.call::<Value>(reader).map_err(|e| e.to_string()));
    assert_eq!(got.unwrap_err(), "panic");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn plain_data_crosses() {
    let w = world();
    let value =
        w.b.run("return {1, 2.5, 'text', true, {1, 2}, key = 'value'}")
            .unwrap();
    let copied = transfer(&value, &w.a.lua).unwrap();
    w.a.lua.globals().set("copied", copied).unwrap();
    let got = w
        .a
        .run("return copied[1] + copied[2] .. copied[3] .. tostring(copied[4]) .. #copied[5] .. copied.key")
        .unwrap();
    assert_eq!(string(&got).unwrap(), "3.5texttrue2value");
    let with_meta = w.b.run("return setmetatable({}, {})").unwrap();
    assert!(transfer(&with_meta, &w.a.lua).is_err());
    let cycle = w.b.run("local t = {} t.self = t return t").unwrap();
    assert!(transfer(&cycle, &w.a.lua).is_err());
}

// --- Robustness the host has to add --------------------------------------

#[test]
fn a_package_cannot_panic_the_host() {
    // In Steel, `(%module-get% (#%module "x") 'y)` panicked the host
    // (steel-spike: control_a_package_can_panic_the_host). Luau errors
    // are Lua errors; these all come back as `Err`, with the host alive
    // and the VM usable.
    let w = world();
    for attempt in [
        "error({})",
        "error(setmetatable({}, {__tostring = function() error('again') end}))",
        "local function f(n) return 1 + f(n + 1) end return f(0)",
        "return string.rep('x', 2^30)",
        "return table.create(2^40)",
        "return buffer.create(2^40)",
        "return string.format('%' .. string.rep('9', 50) .. 'd', 1)",
        "return coroutine.wrap(function() coroutine.yield() end)()()",
    ] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.a.run(attempt)));
        assert!(result.is_ok(), "{attempt} panicked");
    }
    assert_eq!(w.a.run("return 1 + 1").unwrap(), Value::Integer(2));
}

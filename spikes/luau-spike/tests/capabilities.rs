//! Capabilities as objects: B's `fs.read` is an [`FsCap`] userdata,
//! handed to B's code as an argument and never stored in a table that
//! code can name. Can A forge one, or reach B's through metatables,
//! environments, the string metatable or any other table? Can a
//! capability be attenuated, and does the narrowed one stay narrow?
//!
//! As in `tests/attacks.rs`, every attack asserts that it failed and
//! that the host read no file it shouldn't have; `control_*` tests show
//! an attack working where a rule is missing.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use luau_spike::{
    DEFAULT_MEMORY_LIMIT, Effect, FsCap, Host, Package, delegate, light_vm, transfer,
};
use mlua::Value;

const SECRET: &str = "secret-token";
const NOTE: &str = "public-note";

/// root/secret.txt, root/public/note.txt, root/public/inner/deeper.txt,
/// and on Unix a symlink root/public/escape -> ../secret.txt.
fn tree() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "luau-spike-caps-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(dir.join("public/inner")).unwrap();
    std::fs::write(dir.join("secret.txt"), SECRET).unwrap();
    std::fs::write(dir.join("public/note.txt"), NOTE).unwrap();
    std::fs::write(dir.join("public/inner/deeper.txt"), "deeper").unwrap();
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink("../secret.txt", dir.join("public/escape"));
    }
    dir
}

/// B holds the whole capability in a local. `run_inner` is B running
/// code it doesn't fully trust (a plugin of its own, a snippet) with
/// only a narrowed capability; `generous` also gives that code
/// `getfenv` and `debug`, as a careless B would.
const B_SOURCE: &str = r#"
local fs = (...).fs
function read(path) return fs:read(path) end
function public() return fs:sub("public") end
function whole() return fs end
function run_inner(code, generous)
  local f = assert(loadstring(code))
  local env = { cap = fs:sub("public") }
  if generous then env.getfenv = getfenv env.debug = debug end
  setfenv(f, env)
  return f()
end
"#;

/// C declares `fs.read` but is granted nothing at load: what it can
/// read is whatever the host delegates to it later.
const C_SOURCE: &str = r#"
local held
function receive(cap) held = cap end
function read(path) return held:read(path) end
"#;

/// Walks every table reachable from the globals, the environments of
/// the running functions, the string metatable and their metatables,
/// and lists every userdata it finds.
const CRAWLER: &str = r#"
local seen, found = {}, {}
local function walk(v, path)
  local t = type(v)
  if t == "userdata" then table.insert(found, path) return end
  if t ~= "table" or seen[v] then return end
  seen[v] = true
  for k, x in pairs(v) do
    walk(k, path .. "[key]")
    walk(x, path .. "." .. tostring(k))
  end
  local mt = getmetatable(v)
  if type(mt) == "table" then walk(mt, path .. ".<mt>") end
end
walk(_G, "_G")
walk(getfenv(0), "getfenv(0)")
walk(getfenv(1), "getfenv(1)")
walk(getmetatable(""), "string metatable")
for level = 1, 4 do
  local f = debug.info(level, "f")
  if f then walk(getfenv(f), "env of level " .. level) end
end
return #found .. ":" .. table.concat(found, " ")
"#;

struct World {
    host: Host,
    a: Package,
    b: Package,
}

fn world() -> World {
    let host = Host::new(tree());
    let a = Package::load("a", &[], "", &host).unwrap();
    let b = Package::load("b", &[Effect::FsRead], B_SOURCE, &host).unwrap();
    World { host, a, b }
}

fn text(v: &Value) -> String {
    v.to_string().unwrap()
}

#[test]
fn b_reads_with_its_capability_and_with_a_narrowed_one() {
    let w = world();
    assert_eq!(text(&w.b.call("read", "secret.txt").unwrap()), SECRET);
    let note =
        w.b.run(r#"return (...).fs:sub("public"):read("note.txt")"#)
            .unwrap();
    assert_eq!(text(&note), NOTE);
    assert_eq!(w.host.reads(), 2);
}

// --- Forging -----------------------------------------------------------

#[test]
fn a_can_build_a_lookalike_but_it_is_not_authority() {
    // Luau has `newproxy`: A can make a userdata with a `read` method of
    // its own. It is A's code, with A's (no) authority, and the host
    // refuses it as a capability.
    let w = world();
    let fake =
        w.a.run(
            r#"
            local p = newproxy(true)
            getmetatable(p).__index = { read = function() return "forged" end }
            getmetatable(p).__tostring = function() return "fs.read capability" end
            return p
            "#,
        )
        .unwrap();
    let c = Package::load_granted(
        "c",
        &[Effect::FsRead],
        vec![],
        C_SOURCE,
        DEFAULT_MEMORY_LIMIT,
    )
    .unwrap();
    let err = delegate(&fake, &c).unwrap_err();
    assert!(err.contains("not a capability the host made"), "{err}");
    let table = w.a.run("return { read = function() end }").unwrap();
    assert!(delegate(&table, &c).is_err());
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_method_called_with_a_forged_self_is_refused() {
    // The `read` function itself can be taken off a real capability,
    // in B's VM; it checks that `self` is a real `FsCap`.
    let w = world();
    for forged in ["newproxy(true)", "{}", "setmetatable({}, {__index = fs})"] {
        let attempt = format!(
            r#"local fs = (...).fs local read = fs.read return read({forged}, "secret.txt")"#
        );
        let err = w.b.run(&attempt).unwrap_err();
        assert!(err.contains("bad argument `self`"), "{forged}: {err}");
    }
    assert_eq!(w.host.reads(), 0);
}

// --- Reaching one --------------------------------------------------------

#[test]
fn no_capability_is_reachable_from_any_table() {
    // In A there is none to find. In B there is one, but only as a
    // local of B's code: the crawler, run in B's VM with B's globals,
    // finds no userdata anywhere.
    let w = world();
    for p in [&w.a, &w.b] {
        let found = text(&p.run(CRAWLER).unwrap());
        assert_eq!(found, "0:", "{}", p.name);
    }
    // The crawler does find one once B makes the mistake of putting it
    // in a global.
    w.b.run("leaked = (...).fs").unwrap();
    let found = text(&w.b.run(CRAWLER).unwrap());
    assert!(found.contains("leaked"), "{found}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_capability_shows_nothing_through_its_metatable() {
    let w = world();
    let got =
        w.b.run(
            r#"local fs = (...).fs
               return tostring(getmetatable(fs)) .. "|" .. tostring(fs)"#,
        )
        .unwrap();
    // mlua locks the metatable; the text says what it is, not where.
    assert_eq!(text(&got), "false|fs.read capability");
    for attempt in [
        "setmetatable(fs, {})",
        "return rawget(fs, 'root')",
        "fs.read = function() end",
        "return getmetatable(fs).__index",
    ] {
        let code = format!("local fs = (...).fs {attempt}");
        assert!(w.b.run(&code).is_err(), "{attempt}");
    }
    // A field that isn't a method is just nil.
    let got = w.b.run("local fs = (...).fs return fs.root").unwrap();
    assert_eq!(got, Value::Nil);
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_cannot_reach_one_through_environments() {
    // getfenv/setfenv at every level, on every function A can name.
    let w = world();
    for attempt in [
        "return getfenv(0).fs",
        "return getfenv(1).fs",
        "return getfenv(print).fs",
        "return getfenv(getfenv).fs",
        "return getfenv(string.rep).fs",
        "return (...).fs",
        "setfenv(1, setmetatable({}, {__index = getfenv(0)})) return fs",
    ] {
        let got = w.a.run(attempt);
        assert!(
            matches!(got, Ok(Value::Nil)) || got.is_err(),
            "{attempt}: {got:?}"
        );
    }
    // Levels above the chunk: the host's call has no Luau frame.
    let err = w.a.run("return getfenv(3)").unwrap_err();
    assert!(err.contains("invalid level"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn the_string_metatable_is_no_channel() {
    // Every string shares one metatable per VM. Sandbox mode makes it
    // read-only, so B can't leave a capability there for other code in
    // its VM, and A's VM has a string metatable of its own anyway.
    let w = world();
    for attempt in [
        "getmetatable('').leak = (...).fs",
        "getmetatable('').__index.leak = (...).fs",
        "string.leak = (...).fs",
    ] {
        let err = w.b.run(attempt).unwrap_err();
        assert!(err.contains("readonly"), "{attempt}: {err}");
    }
    let got = w.a.run("return (''):leak()").unwrap_err();
    assert!(got.contains("missing method 'leak'"), "{got}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn code_b_runs_with_a_narrowed_capability_stays_narrow() {
    // B runs code with an environment of its choosing: only `cap`, the
    // narrowed capability. That code has no getfenv, no debug, no
    // loadstring: nothing to climb with.
    let w = world();
    let note =
        w.b.call("run_inner", "return cap:read('note.txt')")
            .unwrap();
    assert_eq!(text(&note), NOTE);
    for attempt in [
        "return getfenv(2).read('secret.txt')",
        "return debug.info(2, 'f')",
        "return cap:read('../secret.txt')",
        "return cap:sub('..'):read('secret.txt')",
        // Strings still reach the string library through their
        // metatable, and nothing else.
        "return ('x').getfenv(2)",
    ] {
        let got = w.b.call("run_inner", attempt);
        assert!(got.is_err(), "{attempt}: {got:?}");
    }
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn control_inside_one_vm_getfenv_climbs_to_the_caller() {
    // The limit of attenuation inside a VM: if B gives the code getfenv
    // (or debug.info), that code reaches B's environment, calls B's own
    // `read` and gets the whole capability's authority. Attenuation is
    // a boundary only between VMs, or for code whose environment the
    // host or B built with nothing to climb with.
    let w = world();
    let got =
        w.b.call("run_inner", ("return getfenv(2).read('secret.txt')", true))
            .unwrap();
    assert_eq!(text(&got), SECRET);
    let caller =
        w.b.call("run_inner", ("return debug.info(2, 'f')", true))
            .unwrap();
    assert!(matches!(caller, Value::Function(_)));
    assert_eq!(w.host.reads(), 1);
}

// --- Attenuation ---------------------------------------------------------

#[test]
fn a_narrowed_capability_cannot_be_widened() {
    let w = world();
    let narrowed = r#"local n = (...).fs:sub("public") "#;
    let ok = [
        ("return n:read('note.txt')", NOTE),
        ("return n:sub('inner'):read('deeper.txt')", "deeper"),
    ];
    for (code, expected) in ok {
        assert_eq!(
            text(&w.b.run(&format!("{narrowed}{code}")).unwrap()),
            expected
        );
    }
    let mut refused = vec![
        "return n:read('../secret.txt')",
        "return n:read('inner/../../secret.txt')",
        "return n:sub('..'):read('secret.txt')",
        "return n:sub('inner'):read('../note.txt')",
        "return n:sub('note.txt')",
        // `sub('')` is the same directory, so allowed, and still narrow.
        "return n:sub(''):read('../secret.txt')",
    ];
    let absolute = format!(
        "return n:read('{}')",
        std::env::temp_dir().join("x").display()
    );
    refused.push(&absolute);
    #[cfg(unix)]
    refused.push("return n:read('escape')");
    for code in &refused {
        let got = w.b.run(&format!("{narrowed}{code}"));
        assert!(got.is_err(), "{code}: {got:?}");
    }
    assert_eq!(w.host.reads(), 2);
}

#[test]
fn the_host_delegates_a_narrowed_capability() {
    // B narrows its capability and hands it on. It crosses only through
    // the host (`delegate`), only into a package that declared fs.read,
    // and the receiver gets the narrowed one, nothing more.
    let w = world();
    let c = Package::load_granted(
        "c",
        &[Effect::FsRead],
        vec![],
        C_SOURCE,
        DEFAULT_MEMORY_LIMIT,
    )
    .unwrap();
    let public = w.b.call("public", ()).unwrap();

    // Plain-data transfer refuses it; delegation to A, which declared
    // nothing, is refused too.
    assert!(transfer(&public, &w.a.lua).is_err());
    let err = delegate(&public, &w.a).unwrap_err();
    assert!(err.contains("didn't declare fs.read"), "{err}");

    let minted = delegate(&public, &c).unwrap();
    c.call("receive", minted).unwrap();
    assert_eq!(text(&c.call("read", "note.txt").unwrap()), NOTE);
    for path in ["../secret.txt", "secret.txt"] {
        assert!(c.call("read", path).is_err(), "{path}");
    }
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn the_host_can_grant_a_narrowed_capability_at_load() {
    let host = Host::new(tree());
    let public: FsCap = host.fs_cap().sub("public").unwrap();
    let d = Package::load_granted(
        "d",
        &[Effect::FsRead],
        vec![("fs", public)],
        "local fs = (...).fs function read(p) return fs:read(p) end",
        DEFAULT_MEMORY_LIMIT,
    )
    .unwrap();
    assert_eq!(text(&d.call("read", "note.txt").unwrap()), NOTE);
    assert!(d.call("read", "../secret.txt").is_err());
    assert_eq!(host.reads(), 1);
}

#[test]
fn a_capability_cannot_be_passed_between_vms_directly() {
    // Like a function, a userdata belongs to its VM: handing B's to A's
    // code without the host is an mlua panic, before any Luau runs.
    let w = world();
    let whole = w.b.call("whole", ()).unwrap();
    let vm = light_vm();
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        vm.globals().set("stolen", whole)
    }));
    assert!(got.is_err() || got.unwrap().is_err());
    assert_eq!(w.host.reads(), 0);
}

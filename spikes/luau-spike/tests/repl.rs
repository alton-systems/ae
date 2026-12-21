//! Live programming: a Fennel REPL inside ae. Each line is compiled in
//! a VM that holds no capability, crosses as text, and is loaded into
//! the package's VM as source, compiled there by Luau's own compiler.

use std::path::PathBuf;

use luau_spike::repl::Repl;
use luau_spike::{Effect, Host, Package};
use mlua::Value;
use mlua::chunk::{ChunkMode, Compiler};

const B_SOURCE: &str = r#"
local fs = (...).fs
function read_note() return fs:read("note.txt") end
"#;

fn dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("luau-spike-repl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "a note").unwrap();
    dir
}

fn setup() -> (Host, Repl, Package) {
    let host = Host::new(dir());
    let repl = Repl::new(&host).unwrap();
    let b = Package::load("b", &[Effect::FsRead], B_SOURCE, &host).unwrap();
    (host, repl, b)
}

fn text(v: Value) -> String {
    v.to_string().unwrap()
}

#[test]
fn lines_compile_apart_and_run_in_the_package() {
    let (host, repl, b) = setup();
    assert_eq!(repl.eval("(+ 1 2)", &b).unwrap(), Value::Integer(3));
    // A global outlives its line, in the package's own environment.
    repl.eval(r#"(global greet (fn [n] (.. "hi " n)))"#, &b)
        .unwrap();
    assert_eq!(text(repl.eval("(greet :ae)", &b).unwrap()), "hi ae");
    // The package's own functions, and its capability, as `...`.
    assert_eq!(text(repl.eval("(read_note)", &b).unwrap()), "a note");
    let note = repl
        .eval(r#"(let [caps ...] (caps.fs:read "note.txt"))"#, &b)
        .unwrap();
    assert_eq!(text(note), "a note");
    // What a line compiles to is plain Luau source.
    assert_eq!(
        repl.compile("(greet :ae)").unwrap(),
        r#"return greet("ae")"#
    );
    assert_eq!(host.reads(), 2);
}

#[test]
fn a_line_has_the_package_authority_and_no_more() {
    let (host, repl, b) = setup();
    let a = Package::load("a", &[], "", &host).unwrap();
    let line = r#"(let [caps ...] (caps.fs:read "note.txt"))"#;
    assert!(repl.eval(line, &a).is_err());
    assert_eq!(host.reads(), 0);
    assert!(repl.eval(line, &b).is_ok());
    assert_eq!(host.reads(), 1);
}

#[test]
fn macros_run_in_a_compiler_that_holds_nothing() {
    let (host, repl, _b) = setup();
    for line in [
        r#"(macro m [] (fs:read "note.txt")) (m)"#,
        r#"(macro m [] (read_note)) (m)"#,
        r#"(macro m [] (_G.fs:read "note.txt")) (m)"#,
        r#"(macro m [] (io.open "note.txt")) (m)"#,
    ] {
        assert!(repl.compile(line).is_err(), "{line}");
    }
    // Nothing in the compiler VM is a capability: no userdata
    // anywhere reachable from its globals.
    let found = repl
        .compiler()
        .run(
            r#"
            local seen, n = {}, 0
            local function walk(v)
              if type(v) == "userdata" then n = n + 1 return end
              if type(v) ~= "table" or seen[v] then return end
              seen[v] = true
              for k, x in pairs(v) do walk(k) walk(x) end
            end
            walk(getfenv(0)) walk(_G) walk(...)
            return n
            "#,
        )
        .unwrap();
    assert_eq!(found, Value::Integer(0));
    assert_eq!(host.reads(), 0);
}

#[test]
fn a_runaway_macro_is_interrupted_and_the_repl_goes_on() {
    let (_host, repl, b) = setup();
    let err = repl
        .compile("(macro m [] (while true nil)) (m)")
        .unwrap_err();
    assert!(err.contains("interrupted by the host"), "{err}");
    assert_eq!(repl.eval("(* 6 7)", &b).unwrap(), Value::Integer(42));
}

#[test]
fn a_runaway_line_is_interrupted_in_the_package() {
    let (_host, repl, b) = setup();
    let err = repl.eval("(while true nil)", &b).unwrap_err();
    assert!(err.contains("interrupted by the host"), "{err}");
    assert_eq!(repl.eval("(* 6 7)", &b).unwrap(), Value::Integer(42));
}

#[test]
fn bytecode_never_loads_as_source() {
    // What crosses is text, and the package loads text only. Luau
    // bytecode (from Luau's own compiler, through mlua) given as a
    // chunk in text mode is a syntax error, so even a compiler VM that
    // misbehaved couldn't get bytecode run.
    let (_host, _repl, b) = setup();
    let bytecode = Compiler::new().compile("return 42").unwrap();
    let as_text = b.lua.load(&bytecode[..]).set_mode(ChunkMode::Text).exec();
    assert!(as_text.is_err());
}

#[test]
fn control_binary_mode_would_load_bytecode() {
    // What the host must never do with anything that came from a
    // package: load it in binary mode. Luau doesn't verify bytecode.
    let (_host, _repl, b) = setup();
    let bytecode = Compiler::new().compile("return 42").unwrap();
    let got: i64 = b
        .lua
        .load(&bytecode[..])
        .set_mode(ChunkMode::Binary)
        .eval()
        .unwrap();
    assert_eq!(got, 42);
}

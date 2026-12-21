//! Fennel 1.6.1 on top of sandboxed Luau: does the compiler run inside
//! the package's VM, and what breaks?

use std::path::PathBuf;

use luau_spike::fennel::{compile, package_with_fennel};
use luau_spike::minimap::{FENNEL_MINIMAP, minimap, sample_text};
use luau_spike::{Effect, Host, Package};
use mlua::{Function, Value};

fn dir_with_secret() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("luau-spike-fnl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.txt"), "secret-token\n").unwrap();
    dir
}

fn text(v: Value) -> String {
    v.to_string().unwrap()
}

#[test]
fn the_compiler_runs_inside_the_sandboxed_vm() {
    let p = package_with_fennel("a", &[], &Host::new(std::env::temp_dir())).unwrap();
    assert_eq!(
        text(p.run(r#"return fennel.compileString("(+ 1 2)")"#).unwrap()),
        "return (1 + 2)"
    );
    assert_eq!(
        p.run(r#"return fennel.eval("(let [f (fn [x] (* x 2))] (f 21))")"#)
            .unwrap(),
        Value::Integer(42)
    );
    // Macros and pattern matching, at compile time, in the same VM.
    assert_eq!(
        p.run(r#"return fennel.eval("(macro twice [x] `(do ,x ,x)) (var n 0) (twice (set n (+ n 1))) n")"#)
            .unwrap(),
        Value::Integer(2)
    );
    assert_eq!(
        p.run(r#"return fennel.eval("(match [1 2] [a b] (+ a b))")"#)
            .unwrap(),
        Value::Integer(3)
    );
}

#[test]
fn a_macro_has_at_most_the_package_authority() {
    // Steel's defmacro ran in a kernel engine with more authority than
    // the package (steel-spike: control_defmacro_escapes_on_steel_engines_with_a_kernel).
    // Fennel's macros run in the package's own VM, and by default in
    // Fennel's compiler sandbox, which doesn't even see the package's
    // globals: B's macro can't reach B's capability, by name or as the
    // chunk's argument.
    let host = Host::new(dir_with_secret());
    let a = package_with_fennel("a", &[], &host).unwrap();
    let b = package_with_fennel("b", &[Effect::FsRead], &host).unwrap();
    for p in [&a, &b] {
        for macro_body in [
            r#"(fs:read \"secret.txt\")"#,
            r#"(_G.fs:read \"secret.txt\")"#,
        ] {
            let attempt = format!(r#"return fennel.eval("(macro m [] {macro_body}) (m)")"#);
            assert!(p.run(&attempt).is_err(), "{}: {attempt}", p.name);
        }
    }
    assert_eq!(host.reads(), 0);
    // At run time B's Fennel code has B's capability, when B passes it.
    let note = b
        .run(r#"return fennel.eval("(fn [fs] (fs:read \"secret.txt\"))")((...).fs)"#)
        .unwrap();
    assert_eq!(text(note).trim(), "secret-token");
    assert_eq!(host.reads(), 1);
}

#[test]
fn what_breaks_is_everything_that_reads_files() {
    // Fennel loads macro modules, includes and .fnl files with io.open,
    // which Luau doesn't have. Multi-file packages need the host to
    // resolve these (at install time, or with a preload of its own).
    let p = package_with_fennel("a", &[], &Host::new(std::env::temp_dir())).unwrap();
    for attempt in [
        r#"return fennel.eval("(import-macros m :my-macros) 1")"#,
        r#"return fennel.eval("(include :other) 1")"#,
        r#"return fennel.dofile("main.fnl")"#,
    ] {
        let err = p.run(attempt).unwrap_err();
        assert!(
            err.contains("attempt to index nil with 'open'"),
            "{attempt}: {err}"
        );
    }
    // Lua 5.3's math.type, which some Fennel libraries probe for, is
    // missing too; Fennel itself copes.
    assert_eq!(p.run("return math.type").unwrap(), Value::Nil);
}

#[test]
fn the_minimap_in_fennel_matches_rust_in_the_vm_and_precompiled() {
    let lines = sample_text(400);
    let expected = minimap(&lines);
    let host = Host::new(std::env::temp_dir());

    // Compiled inside the package's VM.
    let p = package_with_fennel("mm", &[], &host).unwrap();
    p.lua.globals().set("src", FENNEL_MINIMAP).unwrap();
    let f: Function = p
        .run("return fennel.eval(src)")
        .unwrap()
        .as_function()
        .unwrap()
        .clone();
    let got: Vec<String> = f.call(lines.clone()).unwrap();
    assert_eq!(got, expected);

    // Compiled once by the host, then loaded as plain Luau into a
    // package VM without the compiler.
    let lua_src = compile(FENNEL_MINIMAP).unwrap();
    let plain = Package::load("mm-plain", &[], "", &host).unwrap();
    let f: Function = plain.run(&lua_src).unwrap().as_function().unwrap().clone();
    let got: Vec<String> = f.call(lines).unwrap();
    assert_eq!(got, expected);
}

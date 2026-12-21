//! Fennel 1.6.1 (`vendor/fennel-1.6.1.lua`, MIT) on top of Luau.
//!
//! Fennel's single-file build registers its modules in
//! `package.preload` and loads them with `require`. Luau has neither,
//! and the light VM has no `require` at all, so [`PACKAGE_SHIM`] gives
//! the package a preload-only `require`: it can load the modules the
//! package itself defined, never a file.

/// Fennel's compiler, as shipped upstream.
pub const FENNEL_SRC: &str = include_str!("../vendor/fennel-1.6.1.lua");

/// A `package` table and a `require` that only reads
/// `package.preload`. Run inside the sandboxed VM, so both are the
/// package's own globals.
pub const PACKAGE_SHIM: &str = r#"
package = { preload = {}, loaded = {}, path = "", config = "/\n;\n?\n!\n-\n" }
function require(name)
  local loaded = package.loaded[name]
  if loaded ~= nil then return loaded end
  local loader = package.preload[name]
  if loader == nil then error("module not found: " .. tostring(name)) end
  local m = loader(name)
  if m == nil then m = true end
  package.loaded[name] = m
  return m
end
"#;

use crate::{Effect, Host, Package};

/// A package with Fennel's compiler loaded inside its own sandboxed
/// VM, as the global `fennel`.
pub fn package_with_fennel(name: &str, effects: &[Effect], host: &Host) -> Result<Package, String> {
    let p = Package::load(name, effects, PACKAGE_SHIM, host)?;
    p.run(&format!("fennel = (function() {FENNEL_SRC} end)()"))?;
    Ok(p)
}

/// Fennel source compiled to Luau source, in a VM of its own: what the
/// host would do once, at install time, so packages don't carry the
/// compiler.
pub fn compile(source: &str) -> Result<String, String> {
    let compiler = package_with_fennel("fennel-compiler", &[], &Host::new(std::env::temp_dir()))?;
    compiler
        .lua
        .globals()
        .set("source", source)
        .map_err(crate::render)?;
    let lua = compiler.run("return fennel.compileString(source)")?;
    lua.to_string().map_err(crate::render)
}

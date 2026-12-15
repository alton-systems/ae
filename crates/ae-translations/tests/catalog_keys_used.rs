//! Every `tr!(...)` call anywhere in the workspace must name a key
//! that exists in the English catalog — `docs/decisions/0016-i18n.md`.
//! This only catches *static* keys (a string literal right after the
//! catalog argument); a dynamically-built key (e.g. a future
//! `command-desc-{name}`) needs its own test next to the data it is
//! built from, asserting every possible name resolves — see
//! `ae-keys` once command descriptions move into the catalog.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("ae-translations sits at <workspace>/crates/ae-translations")
        .to_path_buf()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // `target/` is build output; `ae-translations` is this very
            // crate — its doc comment and this scanner's own source
            // both contain the literal text `tr!(` without being a
            // real call site, so it would pollute its own check.
            let skip = path
                .file_name()
                .is_some_and(|name| name == "target" || name == "ae-translations");
            if skip {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Pulls the first string literal after every real `tr!(` call in
/// `source` — a macro invocation, not a substring of a longer
/// identifier like `include_str!(`, which is why a match is only
/// counted when the character right before `tr!(` is not itself
/// part of an identifier. Good enough as long as the macro's catalog
/// argument (`self.catalog`, `catalog`, ...) never itself contains a
/// `"`, true of every call site in this workspace.
fn tr_keys_in(source: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut offset = 0;
    while let Some(rel) = source[offset..].find("tr!(") {
        let start = offset + rel;
        let after = start + "tr!(".len();
        let is_real_call = source[..start]
            .chars()
            .last()
            .is_none_or(|prev| !prev.is_alphanumeric() && prev != '_');
        if !is_real_call {
            offset = after;
            continue;
        }
        let Some(quote_start) = source[after..].find('"') else {
            offset = after;
            continue;
        };
        let key_start = after + quote_start + 1;
        let Some(quote_end) = source[key_start..].find('"') else {
            offset = key_start;
            continue;
        };
        keys.push(source[key_start..key_start + quote_end].to_string());
        offset = key_start + quote_end + 1;
    }
    keys
}

/// The set of top-level message identifiers a `.ftl` file declares —
/// a line starting at column 0 with `name = ...`; comments (`#`) and
/// continuation lines (indented) are skipped.
fn ftl_keys(source: &str) -> HashSet<String> {
    source
        .lines()
        .filter(|line| !line.starts_with('#') && !line.starts_with(' ') && !line.is_empty())
        .filter_map(|line| line.split_once('=').map(|(id, _)| id.trim().to_string()))
        .collect()
}

#[test]
fn every_used_catalog_key_exists_in_english() {
    let known_keys = ftl_keys(include_str!("../catalogs/en.ftl"));

    let mut files = Vec::new();
    rust_files(&workspace_root().join("crates"), &mut files);

    let mut used_keys_count = 0;
    let mut missing = Vec::new();
    for file in files {
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        for key in tr_keys_in(&source) {
            used_keys_count += 1;
            if !known_keys.contains(&key) {
                missing.push(format!("{key} (used in {})", file.display()));
            }
        }
    }

    // If this ever finds zero `tr!(...)` call sites, the scanner
    // itself is broken (e.g. a call-site convention changed and the
    // pattern it looks for no longer matches anything) — a check
    // that silently always passes is worse than no check at all.
    assert!(
        used_keys_count > 0,
        "found zero tr!(...) call sites in the workspace — the scanner is broken, not the workspace"
    );
    assert!(
        missing.is_empty(),
        "catalog key(s) used but missing from en.ftl:\n{}",
        missing.join("\n")
    );
}

#[test]
fn pt_br_has_no_key_missing_from_english() {
    // The reverse check — catches a typo in pt-BR.ftl itself. Not
    // the same thing as "every English key is translated": with
    // only two keys today the two catalogs are kept symmetric by
    // hand; once the catalogs grow, a key present in English but
    // missing from pt-BR should become a non-fatal warning instead
    // of failing the build (docs/decisions/0016-i18n.md) rather than
    // this hard assertion.
    let known_keys = ftl_keys(include_str!("../catalogs/en.ftl"));
    let pt_br_keys = ftl_keys(include_str!("../catalogs/pt-BR.ftl"));

    let extra: Vec<_> = pt_br_keys.difference(&known_keys).collect();
    assert!(
        extra.is_empty(),
        "pt-BR.ftl has key(s) not in en.ftl: {extra:?}"
    );
}

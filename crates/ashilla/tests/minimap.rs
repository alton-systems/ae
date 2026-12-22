// SPDX-License-Identifier: MPL-2.0

//! The 10,000-line minimap, checked against Rust's.

use ashilla::minimap::{LISP_MINIMAP, minimap, sample_text};
use ashilla::{Data, Host, Package};

#[test]
fn the_minimap_matches_rust() {
    let lines = sample_text(10_000);
    let expected = minimap(&lines);
    let mut p = Package::load("mm", &[], LISP_MINIMAP, &Host::new(std::env::temp_dir())).unwrap();
    let arg = Data::Vector(lines.iter().map(|l| Data::str(l)).collect());
    let Data::List(rows) = p.call("minimap", &[arg]).unwrap() else {
        panic!("not a list");
    };
    let rows: Vec<String> = rows
        .into_iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert_eq!(rows, expected);
}

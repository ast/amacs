//! The workspace itself: what its manifest says, held against what is there.

use std::collections::BTreeSet;
use std::path::Path;

/// The crates that `cargo build` and `cargo test` take without
/// `--workspace` are written out by name, so that the program for Matrix
/// can be left out. A new crate that is not added to the list would be
/// built and tested by nothing that is run every day.
#[test]
fn every_crate_but_the_one_for_matrix_is_a_default_member() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let list = manifest
        .split_once("default-members = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(list, _)| list)
        .expect("the manifest lists its default members");
    let listed: BTreeSet<String> = list
        .split(',')
        .map(|entry| entry.trim().trim_matches('"').to_owned())
        .filter(|entry| !entry.is_empty())
        .collect();
    let there: BTreeSet<String> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "amacs-matrix")
        .map(|name| format!("crates/{name}"))
        .collect();
    assert_eq!(listed, there);
}

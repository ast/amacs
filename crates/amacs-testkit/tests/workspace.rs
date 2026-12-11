//! The workspace itself: what its manifest says, held against what is there.

use std::collections::BTreeSet;
use std::path::Path;

/// The crates that `cargo build` and `cargo test` take without
/// `--workspace` are written out by name, so that the programs for Matrix
/// and for mail can be left out. A new crate that is not added to the list
/// would be built and tested by nothing that is run every day.
#[test]
fn every_crate_but_the_programs_to_choose_is_a_default_member() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let list = manifest
        .split_once("default-members = [")
        .and_then(|(_, rest)| rest.split_once("\n]"))
        .map(|(list, _)| list)
        .expect("the manifest lists its default members");
    // The entries between quotes: what else a line holds, as a comment,
    // is not one.
    let listed: BTreeSet<String> = list
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default())
        .flat_map(|line| line.split('"').skip(1).step_by(2))
        .map(str::to_owned)
        .collect();
    // A crate is a directory with a manifest.
    let there: BTreeSet<String> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().into_string().unwrap())
        .filter(|name| !matches!(name.as_str(), "amacs-matrix" | "amacs-mail"))
        .map(|name| format!("crates/{name}"))
        .collect();
    assert_eq!(listed, there);
}

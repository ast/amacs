//! Which major mode a file opens in: `auto-mode` and what feeds it, in
//! `runtime/core/modes.scm`, with the names of `runtime/modes/languages.scm`.

mod common;

use common::Harness;

fn mode(h: &mut Harness, file: &str, first_line: &str) -> String {
    h.eval(&format!("(auto-mode {file:?} {first_line:?})"))
}

#[test]
fn the_name_of_a_file_decides_its_mode() {
    let mut h = Harness::new(60, 10);
    for (file, expected) in [
        ("/src/main.rs", "rust-mode"),
        ("/src/flake.nix", "nix-mode"),
        ("/src/flake.lock", "json-mode"),
        ("/src/Cargo.lock", "toml-mode"),
        ("/src/.envrc", "sh-mode"),
        ("/src/justfile", "just-mode"),
        ("/src/Justfile", "just-mode"),
        ("/src/Makefile", "makefile-mode"),
        ("/src/CMakeLists.txt", "cmake-mode"),
        ("/src/notes.txt", "text-mode"),
        ("/src/Dockerfile", "dockerfile-mode"),
        ("/src/Dockerfile.dev", "dockerfile-mode"),
        ("/src/.gitignore", "gitignore-mode"),
        ("/etc/systemd/system/amacs.service", "ini-mode"),
        ("/src/fix.patch", "diff-mode"),
        ("/etc/pacman.conf", "conf-mode"),
    ] {
        assert_eq!(mode(&mut h, file, ""), expected, "{file}");
    }
}

#[test]
fn a_whole_name_is_not_the_end_of_another() {
    let mut h = Harness::new(60, 10);
    assert_eq!(mode(&mut h, "/src/NotAMakefile", ""), "#f");
    assert_eq!(mode(&mut h, "/src/my-justfile", ""), "#f");
}

#[test]
fn the_first_line_decides_where_the_name_does_not() {
    let mut h = Harness::new(60, 10);
    for (line, expected) in [
        ("#!/bin/sh", "sh-mode"),
        ("#! /bin/bash -e", "sh-mode"),
        ("#!/usr/bin/env bash", "sh-mode"),
        ("#!/usr/bin/env -S python3.12 -u", "python-mode"),
        ("#!/usr/bin/env LANG=C node", "js-mode"),
        ("#!/nix/store/abc-bash-5.2/bin/bash", "sh-mode"),
        ("#!/usr/bin/env -S just --justfile", "just-mode"),
        ("#!/usr/bin/unheard-of", "#f"),
        ("echo hello", "#f"),
    ] {
        assert_eq!(mode(&mut h, "/src/run", line), expected, "{line}");
    }
    // The name is asked first.
    assert_eq!(mode(&mut h, "/src/run.py", "#!/bin/sh"), "python-mode");
}

#[test]
fn modes_are_added_for_names_programs_and_by_procedures() {
    let mut h = Harness::new(60, 10);
    h.eval(
        "(add-auto-mode! \".rasi\" 'css-mode)
         (add-auto-mode! \"Jenkinsfile\" 'text-mode)
         (add-interpreter-mode! \"fish\" 'sh-mode)
         (add-auto-mode-function!
           (lambda (file line)
             (and (string-search file \"/etc/nginx/\") 'conf-mode)))",
    );
    assert_eq!(mode(&mut h, "/a/theme.rasi", ""), "css-mode");
    assert_eq!(mode(&mut h, "/a/Jenkinsfile", ""), "text-mode");
    assert_eq!(mode(&mut h, "/a/run", "#!/usr/bin/fish"), "sh-mode");
    // A procedure decides before the name does.
    assert_eq!(mode(&mut h, "/etc/nginx/mime.types.json", ""), "conf-mode");
    assert_eq!(mode(&mut h, "/a/b.json", ""), "json-mode");
}

#[test]
fn a_script_without_an_ending_opens_in_the_mode_of_its_program() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    std::fs::write(&path, "#!/usr/bin/env bash\necho hello\n").unwrap();
    let mut h = Harness::new(60, 10);
    h.eval(&format!("(find-file {:?})", path.to_str().unwrap()));
    assert_eq!(h.eval("(major-mode)"), "sh-mode");
    assert_eq!(h.eval("(buffer-language)"), "\"bash\"");
}

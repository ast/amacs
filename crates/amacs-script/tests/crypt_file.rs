//! Encrypted files, visited and saved as any file:
//! `runtime/lib/crypt-file.scm`.

mod common;

use common::Harness;
use common::crypt::{GpgHome, age_key, quoted, wait_for};

/// Visits a file by typing its name.
fn visit(h: &mut Harness, path: &std::path::Path) {
    h.keys("C-x C-f C-a C-k")
        .type_text(path.to_str().unwrap())
        .keys("RET");
    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
    h.wait_until(|h| h.mode_line().contains(&name));
}

#[test]
fn an_encrypted_file_is_visited_edited_and_saved() {
    let home = GpgHome::new();
    home.key("Test Person <test@example.org>", "");
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let file = dir.path().join("notes.md.gpg");
    let mut h = Harness::new(80, 8);
    h.session
        .editor_mut()
        .set_state_directory(Some(state.clone()));
    home.used_by(&mut h);
    wait_for(
        &mut h,
        &format!(
            "(crypt-encrypt \"# Hemligt\\n\" '(\"test@example.org\") {})",
            quoted(&file)
        ),
    );

    assert_eq!(
        h.eval(&format!("(crypt-encrypted? {})", quoted(&file))),
        "#t"
    );
    visit(&mut h, &file);
    assert_eq!(h.text(), "# Hemligt\n");
    assert!(h.mode_line().contains("(Markdown"), "{}", h.mode_line());
    assert_eq!(h.eval("(option 'buffer-secret)"), "#t");
    assert_eq!(h.eval("(buffer-modified?)"), "#f");
    assert_eq!(h.eval("(minor-mode-enabled? 'spell-mode)"), "#f");

    h.keys("M->").type_text("lösenord");
    // Nothing of it goes to the editor's own files.
    assert_eq!(h.session.editor_mut().auto_save(true), 0);
    assert!(!state.join("auto-save").exists());
    assert!(!state.join("undo").exists());
    h.keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(h.eval("(buffer-modified?)"), "#f");
    let bytes = std::fs::read(&file).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("Hemligt"));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "the file, and nothing beside it"
    );

    // Another editor reads what was saved.
    let mut h = Harness::new(80, 8);
    home.used_by(&mut h);
    visit(&mut h, &file);
    assert_eq!(h.text(), "# Hemligt\nlösenord");
}

#[test]
fn a_new_encrypted_file_is_for_who_the_directory_says_or_who_is_asked_for() {
    let home = GpgHome::new();
    home.key("Test Person <test@example.org>", "");
    home.key("Other Person <other@example.org>", "");
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(80, 12);
    home.used_by(&mut h);
    // The directory of the test is one for files of the moment, where a
    // new file is asked about: another test has that.
    h.eval("(set-option! 'crypt-plain-directories '())");

    // Nothing says who: the user is asked, with the keys there are.
    let alone = dir.path().join("alone.gpg");
    visit(&mut h, &alone);
    assert_eq!(h.echo(), "(New file)");
    h.type_text("one").keys("C-x C-s");
    h.wait_until(|h| h.prompt().contains("Encrypt alone.gpg to:"));
    h.type_text("Other").keys("RET");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    let other = wait_for(&mut h, &format!("(crypt-recipients {})", quoted(&alone)));
    // Saved again, it is for who it was for, without a question.
    h.type_text(" more").keys("C-x C-s");
    h.wait_until(|h| h.eval("(buffer-modified?)") == "#f");
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-recipients {})", quoted(&alone))),
        other
    );
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&alone))),
        "\"one more\""
    );

    // A .gpg-id above the file decides, as in the password store, also
    // against who the file was for.
    let store = dir.path().join("store");
    std::fs::create_dir_all(store.join("sub")).unwrap();
    std::fs::write(store.join(".gpg-id"), "# who\ntest@example.org\n\n").unwrap();
    let entry = store.join("sub/entry.gpg");
    wait_for(
        &mut h,
        &format!(
            "(crypt-encrypt \"old\" '(\"other@example.org\") {})",
            quoted(&entry)
        ),
    );
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-recipients {})", quoted(&entry))),
        other
    );
    visit(&mut h, &entry);
    assert_eq!(h.text(), "old");
    h.type_text("new ").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    let now = wait_for(&mut h, &format!("(crypt-recipients {})", quoted(&entry)));
    assert_ne!(now, other, "it is for the one in .gpg-id now");
    assert_eq!(
        h.eval(&format!("(crypt-file-recipients {})", quoted(&entry))),
        "(\"test@example.org\")"
    );
}

#[test]
fn an_age_file_is_visited_and_saved_and_the_file_manager_opens_such_files() {
    let dir = tempfile::tempdir().unwrap();
    let (identity, public) = age_key(dir.path(), "key.txt");
    let store = dir.path().join("store");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join(".age-recipients"), format!("{public}\n")).unwrap();
    let file = store.join("entry.age");
    let mut h = Harness::new(80, 10);
    h.eval("(set-option! 'crypt-age-program \"age\")");
    h.eval("(set-option! 'dired-icons #f)");
    h.eval(&format!(
        "(set-option! 'crypt-age-identities (list {}))",
        quoted(&identity)
    ));
    wait_for(
        &mut h,
        &format!("(crypt-encrypt \"pw\" '(\"{public}\") {})", quoted(&file)),
    );

    assert_eq!(
        h.eval(&format!("(crypt-encrypted? {})", quoted(&file))),
        "#t"
    );

    // RET in the file manager visits it: it is not handed to another
    // program as a file that is not text.
    h.eval(&format!(
        "(dired-open {} {})",
        quoted(&store),
        quoted(&file)
    ));
    h.keys("RET");
    h.wait_until(|h| h.mode_line().contains("entry.age"));
    assert_eq!(h.text(), "pw");
    assert_eq!(h.eval("(option 'buffer-secret)"), "#t");
    h.keys("M->").type_text("2").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&file))),
        "\"pw2\""
    );
}

/// As `agenix -e` does: it decrypts a secret itself, to a file that keeps
/// the name, and runs the editor on that.
#[test]
fn a_file_that_is_not_encrypted_is_read_and_saved_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["nats-env.age", "nats-env.gpg"] {
        let file = dir.path().join(name);
        std::fs::write(&file, "NATS_ADMIN_PASSWORD=x\n").unwrap();
        let mut h = Harness::new(80, 8);
        assert_eq!(
            h.eval(&format!("(crypt-encrypted? {})", quoted(&file))),
            "#f"
        );

        visit(&mut h, &file);
        assert_eq!(h.text(), "NATS_ADMIN_PASSWORD=x\n");
        assert!(h.echo().contains("is not encrypted"), "{}", h.echo());
        // What it holds is a secret all the same.
        assert_eq!(h.eval("(option 'buffer-secret)"), "#t");

        h.keys("M->").type_text("NATS_SYS_PASSWORD=y");
        h.keys("C-x C-s");
        h.wait_until(|h| h.echo().starts_with("Wrote "));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "NATS_ADMIN_PASSWORD=x\nNATS_SYS_PASSWORD=y"
        );
    }
}

/// As `agenix -e` does for a secret that is not there yet: the editor is
/// run on a name with no file, in a directory for files of the moment.
#[test]
fn a_new_file_where_programs_keep_plain_text_is_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let (identity, public) = age_key(dir.path(), "key.txt");
    let mut h = Harness::new(100, 8);
    h.eval("(set-option! 'crypt-age-program \"age\")");
    h.eval(&format!(
        "(set-option! 'crypt-age-identities (list {}))",
        quoted(&identity)
    ));
    h.eval(&format!(
        "(set-option! 'crypt-plain-directories (list {}))",
        quoted(dir.path())
    ));

    // Yes: it is plain, and nothing is asked when it is saved again.
    let plain = dir.path().join("sub").join("new.age");
    std::fs::create_dir(plain.parent().unwrap()).unwrap();
    visit(&mut h, &plain);
    h.type_text("A=1").keys("C-x C-s");
    h.wait_until(|h| h.echo().contains("Save it as plain text"));
    h.type_text("y");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&plain).unwrap(), "A=1");
    assert_eq!(h.eval("(file-handler-note)"), "(plain)");
    h.type_text("2").keys("C-x C-s");
    h.wait_until(|h| h.eval("(buffer-modified?)") == "#f");
    assert_eq!(std::fs::read_to_string(&plain).unwrap(), "A=12");

    // No: it is encrypted as anywhere, to who is asked for.
    let sealed = dir.path().join("sealed.age");
    visit(&mut h, &sealed);
    h.type_text("pw").keys("C-x C-s");
    h.wait_until(|h| h.echo().contains("Save it as plain text"));
    h.type_text("n");
    h.wait_until(|h| h.prompt().contains("Encrypt sealed.age to"));
    h.type_text(&public).keys("RET");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&sealed))),
        "\"pw\""
    );
    // Who it is for is kept with the buffer, and not asked for again.
    h.type_text("2").keys("C-x C-s");
    h.wait_until(|h| h.eval("(buffer-modified?)") == "#f");
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&sealed))),
        "\"pw2\""
    );
}

#[test]
fn what_is_known_of_a_file_is_gone_with_its_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let (identity, public) = age_key(dir.path(), "key.txt");
    let file = dir.path().join("entry.age");
    std::fs::write(&file, "plain\n").unwrap();
    let mut h = Harness::new(80, 8);
    h.eval("(set-option! 'crypt-age-program \"age\")");
    h.eval(&format!(
        "(set-option! 'crypt-age-identities (list {}))",
        quoted(&identity)
    ));
    std::fs::write(dir.path().join(".age-recipients"), format!("{public}\n")).unwrap();

    visit(&mut h, &file);
    assert_eq!(h.eval("(file-handler-note)"), "(plain)");
    h.eval("(kill-buffer (buffer-name))");

    // The file is an encrypted one now: it is read and written as one.
    wait_for(
        &mut h,
        &format!(
            "(crypt-encrypt \"sealed\" '(\"{public}\") {})",
            quoted(&file)
        ),
    );
    visit(&mut h, &file);
    assert_eq!(h.text(), "sealed");
    assert_eq!(h.eval("(car (file-handler-note))"), "encrypted");
    h.keys("M->").type_text("!").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(
        h.eval(&format!("(crypt-encrypted? {})", quoted(&file))),
        "#t"
    );
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&file))),
        "\"sealed!\""
    );
}

#[test]
fn an_encrypted_file_is_known_by_what_it_holds_whatever_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let (identity, public) = age_key(dir.path(), "key.txt");
    let mut h = Harness::new(80, 8);
    h.eval("(set-option! 'crypt-age-program \"age\")");
    h.eval(&format!(
        "(set-option! 'crypt-age-identities (list {}))",
        quoted(&identity)
    ));
    std::fs::write(dir.path().join(".age-recipients"), format!("{public}\n")).unwrap();
    let sealed = dir.path().join("sealed.age");
    wait_for(
        &mut h,
        &format!(
            "(crypt-encrypt \"# Rubrik\\n\" '(\"{public}\") {})",
            quoted(&sealed)
        ),
    );
    let file = dir.path().join("notes.md");
    std::fs::rename(&sealed, &file).unwrap();

    assert_eq!(
        h.eval(&format!("(file-type {})", quoted(&file))),
        "\"application/age\""
    );
    assert_eq!(h.eval(&format!("(crypt-backend {})", quoted(&file))), "age");
    visit(&mut h, &file);
    assert_eq!(h.text(), "# Rubrik\n");
    assert!(h.mode_line().contains("(Markdown"), "{}", h.mode_line());
    assert_eq!(h.eval("(option 'buffer-secret)"), "#t");
    h.keys("M->").type_text("mer").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert!(
        std::fs::read(&file)
            .unwrap()
            .starts_with(b"age-encryption.org/v1\n")
    );
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&file))),
        "\"# Rubrik\\nmer\""
    );
}

/// A program that stands in for nix-instantiate: it writes what it was
/// asked to a file and answers with what the test says.
fn fake_nix(dir: &std::path::Path, answer: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("fake-nix");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' '{answer}'\n",
            dir.join("asked").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[test]
fn a_secret_of_agenix_is_written_for_who_its_rules_say() {
    let dir = tempfile::tempdir().unwrap();
    let (identity, public) = age_key(dir.path(), "key.txt");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("secrets")).unwrap();
    std::fs::write(repo.join("secrets.nix"), "{ }\n").unwrap();
    let mut h = Harness::new(100, 8);
    h.eval("(set-option! 'crypt-age-program \"age\")");
    h.eval("(set-option! 'crypt-plain-directories '())");
    h.eval(&format!(
        "(set-option! 'crypt-age-identities (list {}))",
        quoted(&identity)
    ));
    assert_eq!(h.eval("(crypt-recipient-finders)"), "(directory agenix)");

    // A new secret is for the keys of its rule, and nobody is asked.
    let program = fake_nix(dir.path(), &format!("[\"{public}\"]"));
    h.eval(&format!(
        "(set-option! 'agenix-nix-program {})",
        quoted(&program)
    ));
    let secret = repo.join("secrets").join("new.age");
    visit(&mut h, &secret);
    h.type_text("pw").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(
        wait_for(&mut h, &format!("(crypt-decrypt {})", quoted(&secret))),
        "\"pw\""
    );
    let asked = std::fs::read_to_string(dir.path().join("asked")).unwrap();
    assert!(asked.contains("name = \"secrets/new.age\""), "{asked}");
    assert!(
        asked.contains(&format!("{}\"", repo.join("secrets.nix").display())),
        "{asked}"
    );

    // A file that the rules do not name is asked about, as any new file.
    fake_nix(dir.path(), "null");
    assert_eq!(
        wait_for(
            &mut h,
            &format!("(agenix-recipients {})", quoted(&repo.join("other.age")))
        ),
        "#f"
    );
    // Rules that cannot be evaluated are an error, and nothing is written.
    std::fs::write(
        &program,
        "#!/bin/sh\necho 'error: syntax error' >&2\nexit 1\n",
    )
    .unwrap();
    assert_eq!(
        wait_for(
            &mut h,
            &format!("(agenix-recipients {})", quoted(&repo.join("other.age")))
        ),
        "(error \"secrets.nix: error: syntax error\")"
    );
    // Where there are no rules, nothing is evaluated.
    assert_eq!(
        wait_for(
            &mut h,
            &format!(
                "(agenix-recipients {})",
                quoted(&dir.path().join("lone.age"))
            )
        ),
        "#f"
    );
}

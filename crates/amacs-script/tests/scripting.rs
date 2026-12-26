//! End-to-end tests of the Scheme integration: keys in, screen out, with
//! commands, hooks and modes defined in Scheme.

mod common;

use std::time::{Duration, Instant};

use amacs_proto::InputEvent;
use common::Harness;

#[test]
fn evaluates_expressions() {
    let mut h = Harness::new(70, 8);
    assert_eq!(h.eval("(+ 1 2)"), "3");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
    assert_eq!(h.eval("(define x 5)"), "");
    assert_eq!(h.eval("(list x 'sym \"str\")"), "(5 sym \"str\")");
}

#[test]
fn a_scheme_command_bound_to_a_key_is_one_undo_step() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (insert-banner)
             "Insert a banner line."
             (call-command 'move-beginning-of-line)
             (insert "== ")
             (call-command 'move-end-of-line)
             (insert " =="))
           (global-set-key "C-c b" 'insert-banner)"#,
    );
    h.type_text("title").keys("C-c b");
    assert_eq!(h.text(), "== title ==");
    h.keys("C-/");
    assert_eq!(h.text(), "title");
    h.keys("M-x").type_text("insert-ban").keys("TAB RET");
    assert_eq!(h.text(), "== title ==");
}

#[test]
fn built_in_keys_can_be_rebound_to_scheme_commands() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (kill-region-or-backward-kill-word)
             "Kill the region if it is active, else the word before point."
             (if (region-active?)
                 (call-command 'kill-region)
                 (call-command 'backward-kill-word)))
           (global-set-key "C-w" 'kill-region-or-backward-kill-word)
           (global-set-key "C-h" 'delete-backward-char)"#,
    );
    h.type_text("one two three").keys("C-w");
    assert_eq!(h.text(), "one two ");
    h.keys("C-h C-h");
    assert_eq!(h.text(), "one tw");
    h.keys("C-a C-SPC M-f C-w");
    assert_eq!(h.text(), " tw");
}

#[test]
fn prefix_arguments_reach_scheme_commands() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (show-arg)
             "Show the prefix argument."
             (message "arg " (prefix-arg) " given " (prefix-arg-given?)))
           (global-set-key "C-c a" 'show-arg)"#,
    );
    h.keys("C-c a");
    assert!(h.echo().contains("arg 1 given #f"), "{}", h.echo());
    h.keys("C-u 7 C-c a");
    assert!(h.echo().contains("arg 7 given #t"), "{}", h.echo());
}

#[test]
fn a_command_can_wait_for_minibuffer_input() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (greet)
             "Ask for a name and a greeting, and insert them."
             (insert "[")
             (let* ((name (read-string "Name: "))
                    (greeting (read-string "Greeting: " "Hello")))
               (insert greeting ", " name "]")))
           (global-set-key "C-c g" 'greet)"#,
    );
    h.keys("C-c g");
    assert_eq!(h.echo(), "Name:");
    assert_eq!(
        h.text(),
        "",
        "the minibuffer is selected while the command waits"
    );
    h.type_text("Albin").keys("RET");
    assert_eq!(h.echo(), "Greeting: Hello");
    h.keys("RET");
    assert_eq!(h.text(), "[Hello, Albin]");
    assert_eq!(h.eval("(%waiting-count)"), "0");
}

#[test]
fn quitting_a_prompt_abandons_the_command() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (ask)
             "Ask and insert."
             (insert (read-string "Word: ")))
           (global-set-key "C-c a" 'ask)"#,
    );
    h.keys("C-c a").type_text("abc").keys("C-g");
    assert_eq!(h.echo(), "Quit");
    assert_eq!(h.text(), "");
    assert_eq!(
        h.eval("(%waiting-count)"),
        "0",
        "the abandoned command is not kept"
    );
    h.keys("C-c a").type_text("xyz").keys("RET");
    assert_eq!(h.text(), "xyz");
}

#[test]
fn yes_or_no_questions() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (confirm)
             "Ask and report."
             (message (if (y-or-n? "Really?") "yes" "no")))
           (global-set-key "C-c y" 'confirm)"#,
    );
    h.keys("C-c y");
    assert_eq!(h.echo(), "Really? (y or n)");
    h.type_text("y");
    assert_eq!(h.echo(), "yes");
    h.keys("C-c y").type_text("n");
    assert_eq!(h.echo(), "no");
    h.keys("C-c y C-g");
    assert_eq!(h.echo(), "Quit");
}

#[test]
fn errors_in_commands_are_reported_and_logged() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (broken)
             "Fail after editing."
             (insert "partial")
             (car 5))
           (global-set-key "C-c x" 'broken)"#,
    );
    h.keys("C-c x");
    assert!(
        h.echo().contains("car: expected a pair, got 5"),
        "{}",
        h.echo()
    );
    assert_eq!(h.text(), "partial");
    h.keys("C-/");
    assert_eq!(
        h.text(),
        "",
        "the failed command's edits are still one undo step"
    );
    let log = h.eval(r#"(buffer-string "*Messages*")"#);
    assert!(log.contains("car: expected a pair, got 5"), "{log}");
    h.type_text("ok");
    assert_eq!(h.text(), "ok");
}

#[test]
fn primitives_check_their_arguments() {
    let mut h = Harness::new(70, 8);
    let arity = h.session.eval("(goto-char)").unwrap_err();
    assert!(
        arity
            .summary
            .contains("goto-char: expected 1 argument, got 0"),
        "{}",
        arity.summary
    );
    let kind = h.session.eval("(goto-char \"x\")").unwrap_err();
    assert!(
        kind.summary.contains("argument 1 must be an integer"),
        "{}",
        kind.summary
    );
    let range = h.session.eval("(goto-char 99)").unwrap_err();
    assert!(
        range
            .summary
            .contains("position 99 is outside the buffer (0 to 0)"),
        "{}",
        range.summary
    );
}

#[test]
fn eval_expression_shows_the_result() {
    let mut h = Harness::new(70, 8);
    h.keys("M-:").type_text("(* 6 7)").keys("RET");
    assert_eq!(h.echo(), "42");
    h.keys("M-:").type_text("(undefined-function)").keys("RET");
    assert!(
        h.echo().contains("unbound variable: undefined-function"),
        "{}",
        h.echo()
    );
}

#[test]
fn eval_buffer_defines_commands_from_the_buffer() {
    let mut h = Harness::new(70, 8);
    h.session.handle_event(InputEvent::Paste(
        "(define-command (from-buffer) \"Say so.\" (message \"defined in a buffer\"))".to_owned(),
    ));
    h.keys("M-x").type_text("eval-buffer").keys("RET");
    h.keys("M-x").type_text("from-buffer").keys("RET");
    assert_eq!(h.echo(), "defined in a buffer");
}

#[test]
fn code_of_a_module_is_evaluated_in_it() {
    let mut h = Harness::new(70, 8);
    h.session.handle_event(InputEvent::Paste(
        "(module greet (export greeting))\n\
         (define (greeting) (string-append \"hello \" (who)))\n\
         (define (who) \"world\")\n"
            .to_owned(),
    ));
    h.keys("M-x").type_text("eval-buffer").keys("RET");
    assert_eq!(h.eval("(greeting)"), "\"hello world\"");
    assert_eq!(h.eval("(buffer-module)"), "greet");
    // A line that looks like the form, in a string or a comment of a
    // buffer that is of no module, is not one.
    h.eval("(switch-to-buffer \"loose\")");
    h.session.handle_event(InputEvent::Paste(
        ";; an example:\n(define doc \"\n(module fake)\")\n(module late)\n".to_owned(),
    ));
    assert_eq!(h.eval("(buffer-module)"), "#f");
    h.eval("(switch-to-buffer \"*scratch*\")");
    // A private procedure written anew in the buffer and evaluated there
    // is the module's.
    h.session
        .handle_event(InputEvent::Paste("(define (who) \"there\")".to_owned()));
    h.keys("M-x").type_text("eval-last-sexp").keys("RET");
    assert_eq!(h.eval("(greeting)"), "\"hello there\"");
    assert_eq!(h.eval("(bound? 'who)"), "#f");
}

#[test]
fn code_of_a_module_that_was_not_read_yet_is_evaluated_as_it_is() {
    // A new file: its `module` form has not been evaluated, so there is no
    // module to evaluate in. The form itself can be, and what follows it.
    let mut h = Harness::new(70, 8);
    h.session.handle_event(InputEvent::Paste(
        "(module fresh (export fresh-value))\n(+ 1 2)".to_owned(),
    ));
    h.keys("M-x").type_text("eval-last-sexp").keys("RET");
    assert_eq!(h.echo(), "3");
    assert_eq!(h.eval("(module? 'fresh)"), "#f");
    // Once the buffer was evaluated the module is there, and what is
    // evaluated in the buffer from then on is its code.
    h.keys("M-x").type_text("eval-buffer").keys("RET");
    assert_eq!(h.eval("(module? 'fresh)"), "#t");
    h.session
        .handle_event(InputEvent::Paste("\n(define (inner) 7)".to_owned()));
    h.keys("M-x").type_text("eval-last-sexp").keys("RET");
    assert_eq!(
        h.eval("(list (bound? 'inner) (bound? 'fresh:inner))"),
        "(#f #t)"
    );
}

#[test]
fn what_follows_a_form_that_waits_is_still_code_of_the_module() {
    let mut h = Harness::new(70, 8);
    h.eval(
        "(module patient (export patient-value))
         (define before 1)
         (define answer (read-string \"Name: \"))
         (define (hidden) (string-length answer))
         (define (patient-value) (+ before (hidden)))",
    );
    assert_eq!(h.echo(), "Name:");
    h.type_text("four").keys("RET");
    assert_eq!(h.eval("(patient-value)"), "5");
    assert_eq!(
        h.eval("(list (bound? 'hidden) (bound? 'patient:hidden) (bound? 'answer))"),
        "(#f #t #f)"
    );
}

#[test]
fn what_follows_a_form_that_waits_is_still_read_without_regard_to_case() {
    let mut h = Harness::new(70, 8);
    h.eval(
        "#!fold-case
         (DEFINE Answer (read-string \"Name: \"))
         (DEFINE (Shouted) (STRING-UPCASE ANSWER))",
    );
    assert_eq!(h.echo(), "Name:");
    h.type_text("four").keys("RET");
    assert_eq!(h.eval("(shouted)"), "\"FOUR\"");
}

#[test]
fn a_port_on_a_file_takes_the_name_as_the_editor_does() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "first line\nsecond\n").unwrap();
    std::fs::write(dir.path().join("bytes.bin"), [0_u8, 255, 7]).unwrap();
    let mut h = Harness::new(70, 8);
    // The working directory is that of the buffer's file.
    h.eval(&format!("(find-file {:?})", dir.path().join("notes.txt")));
    assert_eq!(
        h.eval("(let ((port (open-input-file \"notes.txt\"))) (list (read-line port) (read-line port)))"),
        "(\"first line\" \"second\")"
    );
    assert_eq!(
        h.eval("(call-with-input-file \"./notes.txt\" read-line)"),
        "\"first line\""
    );
    assert_eq!(
        h.eval("(read-bytevector 8 (open-binary-input-file \"bytes.bin\"))"),
        "#u8(0 255 7)"
    );
    let missing =
        h.eval("(guard (e (#t (error-object-message e))) (open-input-file \"none.txt\"))");
    assert!(missing.contains("cannot read"), "{missing}");
}

#[test]
fn a_file_whose_bytes_are_not_its_text_is_read_and_written_by_a_handler() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.md.rev");
    std::fs::write(&path, "olleh").unwrap();
    let mut h = Harness::new(70, 8);
    // A handler that keeps the text backwards on disk, and waits as one
    // that runs a program does.
    h.eval(
        "(define (backwards text) (list->string (reverse (string->list text))))
         (define-file-handler \".rev\"
           (lambda (path) (sleep-for 5) (backwards (read-file path)))
           (lambda (path text) (sleep-for 5) (write-file path (backwards text))))",
    );
    h.keys("C-x C-f C-a C-k")
        .type_text(path.to_str().unwrap())
        .keys("RET");
    h.wait_until(|h| h.mode_line().contains("notes.md.rev"));
    assert_eq!(h.text(), "hello");
    assert!(
        h.mode_line().contains("(Markdown"),
        "the mode of the name without the suffix: {}",
        h.mode_line()
    );
    assert_eq!(h.eval("(buffer-modified?)"), "#f");
    assert_eq!(
        h.eval("(buffer-file-name)"),
        format!("{:?}", path.display().to_string())
    );

    h.keys("M->").type_text(" there");
    assert_eq!(h.eval("(buffer-modified?)"), "#t");
    h.keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ereht olleh");
    assert_eq!(h.eval("(buffer-modified?)"), "#f");

    // Read again when something else changed the file.
    std::fs::write(&path, "wen").unwrap();
    h.keys("M-x").type_text("revert-buffer").keys("RET");
    h.wait_until(|h| h.text() == "new");
    assert_eq!(h.eval("(buffer-modified?)"), "#f");

    // From Scheme, the file is there when find-file returns; a file that
    // does not exist yet is a new one, and a secret is one from the start.
    let secret = dir.path().join("key.sec");
    h.eval(
        "(define-file-handler \".sec\"
           (lambda (path) (read-file path))
           (lambda (path text) (write-file path text))
           #t)",
    );
    h.eval(&format!("(find-file {:?})", secret.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("key.sec"));
    assert_eq!(h.echo(), "(New file)");
    assert_eq!(h.eval("(option 'buffer-secret)"), "#t");
    h.type_text("s3cret").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&secret).unwrap(), "s3cret");
    // A file that a buffer visits is shown, not read again.
    std::fs::write(&path, "desu ton").unwrap();
    h.eval(&format!("(find-file {:?})", path.display().to_string()));
    assert!(h.mode_line().contains("notes.md.rev"), "{}", h.mode_line());
    assert_eq!(h.text(), "new");
    assert_eq!(h.eval("(option 'buffer-secret)"), "#f");
}

#[test]
fn a_handler_keeps_a_note_with_the_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("count.cnt");
    std::fs::write(&path, "a").unwrap();
    let mut h = Harness::new(70, 8);
    // The note counts how often the file was read or written, and the
    // file is written with what the note was.
    h.eval(
        "(define-file-handler \".cnt\"
           (lambda (path) (cons (read-file path) 1))
           (lambda (path text note)
             (write-file path (string-append text (if note (number->string note) \"new\")))
             (+ (or note 0) 1)))",
    );
    h.eval(&format!("(find-file {:?})", path.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("count.cnt"));
    assert_eq!(h.text(), "a");
    assert_eq!(h.eval("(file-handler-note)"), "1");
    h.keys("M->").type_text("b").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab1");
    assert_eq!(h.eval("(file-handler-note)"), "2");
    h.type_text("c").keys("C-x C-s");
    h.wait_until(|h| h.eval("(buffer-modified?)") == "#f");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc2");

    // Read again, the note is what reading gives.
    h.keys("M-x").type_text("revert-buffer").keys("RET");
    h.wait_until(|h| h.text() == "abc2");
    assert_eq!(h.eval("(file-handler-note)"), "1");

    // A new file has no note until it is written.
    let new = dir.path().join("other.cnt");
    h.eval(&format!("(find-file {:?})", new.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("other.cnt"));
    assert_eq!(h.eval("(file-handler-note)"), "#f");
    h.type_text("x").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "xnew");
    assert_eq!(h.eval("(file-handler-note)"), "1");

    // The note is of the buffer: it is gone with it.
    h.eval("(kill-buffer \"count.cnt\")");
    h.eval(&format!("(find-file {:?})", path.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("count.cnt"));
    assert_eq!(h.eval("(file-handler-note)"), "1");
}

#[test]
fn a_handler_takes_files_by_what_they_hold() {
    // The key is a media type: the name of the file says nothing.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.txt");
    std::fs::write(&path, "%!PS-Adobe-3.0\nshowpage\n").unwrap();
    let other = dir.path().join("plain.txt");
    std::fs::write(&other, "showpage\n").unwrap();
    let mut h = Harness::new(70, 8);
    h.eval(
        "(define-file-handler \"application/postscript\"
           (lambda (path) (string-upcase (read-file path)))
           (lambda (path text) (write-file path text)))",
    );
    h.eval(&format!("(find-file {:?})", path.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("page.txt"));
    assert_eq!(h.text(), "%!PS-ADOBE-3.0\nSHOWPAGE\n");
    assert!(
        h.mode_line().contains("(Text"),
        "the mode of the whole name: {}",
        h.mode_line()
    );
    h.keys("M->").type_text("more").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "%!PS-ADOBE-3.0\nSHOWPAGE\nmore"
    );

    // The end of a name may have a directory in it, and is no type then.
    assert_eq!(
        h.eval(
            "(define-file-handler \"/vault.age\" read-file write-file)
             (car (file-handler \"/somewhere/vault.age\"))"
        ),
        "\"/vault.age\""
    );

    // A file of the same name that holds something else is read as it is.
    h.eval(&format!("(find-file {:?})", other.display().to_string()));
    assert_eq!(h.text(), "showpage\n");
    assert_eq!(
        h.eval(&format!("(file-handler {:?})", other.display().to_string())),
        "#f"
    );
}

#[test]
fn handlers_and_viewers_leave_alone_what_is_not_theirs() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(70, 8);
    h.eval(
        "(define shown #f)
         (define-file-viewer \".pic\" (lambda (path) (set! shown path)))
         (define-file-handler \".rev\" read-file write-file)",
    );

    // A name with no file yet is a new file, whatever it ends in, and it
    // is written as text.
    let new = dir.path().join("new.pic");
    h.eval(&format!("(find-file {:?})", new.display().to_string()));
    assert!(h.mode_line().contains("new.pic"), "{}", h.mode_line());
    assert_eq!(h.eval("shown"), "#f");
    h.type_text("drawn").keys("C-x C-s");
    h.wait_until(|h| h.echo().starts_with("Wrote "));
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "drawn");

    // A file that is there goes to the viewer.
    let old = dir.path().join("old.pic");
    std::fs::write(&old, "a picture\n").unwrap();
    h.eval(&format!("(find-file {:?})", old.display().to_string()));
    assert_eq!(h.eval("shown"), format!("{:?}", old.display().to_string()));

    // A directory is one whatever its name ends in.
    let folder = dir.path().join("folder.rev");
    std::fs::create_dir(&folder).unwrap();
    h.eval(&format!("(find-file {:?})", folder.display().to_string()));
    h.wait_until(|h| h.mode_line().contains("(Dired)"));
}

#[test]
fn text_that_became_something_else_is_not_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plot.dat");
    std::fs::write(&path, "to come\n").unwrap();
    let mut h = Harness::new(70, 8);
    h.eval(&format!("(find-file {:?})", path.display().to_string()));
    assert_eq!(h.text(), "to come\n");
    std::fs::write(&path, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();
    h.keys("M-x").type_text("revert-buffer").keys("RET");
    h.wait_until(|h| h.echo().contains("is no text any more"));
    assert_eq!(h.text(), "to come\n");
}

#[test]
fn a_buffer_that_leaves_special_mode_can_be_typed_into() {
    let mut h = Harness::new(70, 8);
    h.eval("(switch-to-buffer \"notes\") (special-mode)");
    assert_eq!(h.eval("(buffer-read-only?)"), "#t");
    h.eval("(text-mode)");
    assert_eq!(h.eval("(buffer-read-only?)"), "#f");
    h.type_text("typed");
    assert_eq!(h.text(), "typed");
}

#[test]
fn a_read_only_buffer_that_is_not_erased_stays_narrowed() {
    let mut h = Harness::new(70, 8);
    h.eval("(switch-to-buffer \"kept\") (insert \"one two three\") (narrow-to-region 4 7)");
    h.eval("(set-buffer-read-only! #t)");
    assert!(
        h.eval("(guard (e (#t (error-object->string e))) (erase-buffer))")
            .contains("read-only")
    );
    assert_eq!(
        h.eval("(list (buffer-narrowed?) (point-min) (point-max))"),
        "(#t 4 7)"
    );
    // One that can be changed is erased, the whole of it.
    h.eval("(set-buffer-read-only! #f) (erase-buffer)");
    assert_eq!(
        h.eval("(list (buffer-narrowed?) (point-min) (point-max))"),
        "(#f 0 0)"
    );
}

#[test]
fn a_program_is_given_variables_and_the_system_gives_random_bytes() {
    let mut h = Harness::new(70, 8);
    h.eval("(define out #f)");
    h.eval(
        "(run-later (lambda ()
           (set! out (run-process \"sh\" '(\"-c\" \"printf %s \\\"$AMACS_TEST_ONE-$AMACS_TEST_TWO\\\"; cat\")
                                  \"in\"
                                  '((\"AMACS_TEST_ONE\" \"a b\") (\"AMACS_TEST_TWO\" \"c\"))))))",
    );
    h.wait_until(|h| h.eval("out") != "#f");
    assert_eq!(h.eval("out"), "(0 \"a b-cin\" \"\")");

    assert_eq!(h.eval("(length (random-bytes 32))"), "32");
    assert_eq!(
        h.eval("(every (lambda (byte) (<= 0 byte 255)) (random-bytes 64))"),
        "#t"
    );
    assert_ne!(h.eval("(random-bytes 16)"), h.eval("(random-bytes 16)"));
    assert_eq!(h.eval("(random-bytes 0)"), "()");
}

#[test]
fn a_procedure_runs_after_a_time_unless_its_timer_is_cancelled() {
    let mut h = Harness::new(70, 8);
    h.eval(
        "(define ran '())
         (define kept (run-after 30 (lambda () (set! ran (cons 'kept ran)))))
         (define stopped (run-after 30 (lambda () (set! ran (cons 'stopped ran)))))
         (cancel-timer! stopped)",
    );
    assert_eq!(h.eval("ran"), "()", "the editor went on meanwhile");
    h.type_text("typed while waiting");
    assert_eq!(h.text(), "typed while waiting");
    h.wait_until(|h| h.eval("ran") == "(kept)");
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(h.eval("ran"), "(kept)");
    h.eval("(cancel-timer! kept)");
}

#[test]
fn a_secret_is_read_without_showing_or_keeping_it() {
    let mut h = Harness::new(70, 8);
    h.eval(
        "(define seen '())
         (add-hook! 'prompt-change-hook
                    (lambda (kind input) (set! seen (cons input seen))))
         (define got #f)
         (define-command (ask-secret) \"Ask for a secret.\"
           (set! got (read-passwd \"Password: \")))
         (define-command (ask-word) \"Ask for a word.\"
           (set! got (read-string \"Word: \")))",
    );
    h.keys("M-x").type_text("ask-secret").keys("RET");
    h.type_text("hunter2");
    assert_eq!(h.prompt(), "Password: *******");
    assert!(!h.screen.text().contains("hunter2"));
    h.keys("RET");
    assert_eq!(h.eval("got"), "\"hunter2\"");
    assert_eq!(h.eval("(member \"hunter2\" seen)"), "#f", "no hook saw it");

    // It is in no history: the last thing typed at a prompt is not it.
    h.keys("M-x").type_text("ask-word").keys("RET");
    h.keys("M-p");
    assert!(!h.prompt().contains("hunter2"), "{}", h.prompt());
    h.keys("C-g");

    // Given up, it is not left in the minibuffer either.
    h.keys("M-x").type_text("ask-secret").keys("RET");
    h.type_text("other").keys("C-g");
    h.keys("M-x").type_text("ask-word").keys("RET");
    assert_eq!(h.prompt(), "Word:");
    h.keys("C-/");
    assert_eq!(h.prompt(), "Word:", "nor in what can be undone");
}

#[test]
fn runaway_scheme_code_can_be_interrupted() {
    let mut h = Harness::new(70, 8);
    h.eval("(define (spin) (spin))");
    let interrupt = h.session.interrupt_handle();
    assert!(!interrupt.interrupt(), "nothing is running yet");

    // Typing runs Scheme too, for a moment: an interrupt that came then
    // would be spent before the loop starts, which would then go on for
    // ever. So the watchdog starts when the expression is about to be
    // evaluated, and goes on until the loop was left.
    let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let left = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watchdog = std::thread::spawn({
        let (armed, left) = (armed.clone(), left.clone());
        move || {
            use std::sync::atomic::Ordering::SeqCst;
            let start = Instant::now();
            let mut interrupted = false;
            while !left.load(SeqCst) {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the loop never ended"
                );
                if armed.load(SeqCst) {
                    interrupted |= interrupt.interrupt();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(interrupted, "the loop never started");
        }
    });
    h.keys("M-:").type_text("(spin)");
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    h.keys("RET");
    left.store(true, std::sync::atomic::Ordering::SeqCst);
    watchdog.join().unwrap();
    assert!(h.echo().contains("interrupted"), "{}", h.echo());

    assert_eq!(
        h.eval("(+ 1 1)"),
        "2",
        "the interpreter works after an interrupt"
    );
    h.type_text("still editing");
    assert_eq!(h.text(), "still editing");
}

#[test]
fn files_get_their_major_mode_from_their_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.scm");
    std::fs::write(&path, "(define\tx 1)\n").unwrap();

    let mut h = Harness::new(70, 8);
    h.eval(r#"(add-hook! 'scheme-mode-hook (lambda () (set-local! 'tab-width 4)))"#);
    h.eval(&format!("(find-file {:?})", path.to_str().unwrap()));
    assert_eq!(h.mode_line(), " --  config.scm   L1 C0  (Scheme)");
    assert_eq!(
        h.screen.row(0),
        "(define x 1)",
        "the tab stops come from the mode hook"
    );
    assert_eq!(h.eval("(option 'tab-width)"), "4");
    h.keys("C-x b RET");
    assert_eq!(h.eval("(option 'tab-width)"), "8");
}

#[test]
fn source_files_are_highlighted_and_indented_by_their_mode() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {\n}\n").unwrap();
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(add-hook! 'prog-mode-hook (lambda () (set-local! 'line-numbers 'relative)))
           (enable-mode! 'auto-pair-mode)
           (global-set-key "C-c t" 'toggle-theme)"#,
    );
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    assert!(h.mode_line().ends_with("(Rust)"), "{}", h.mode_line());
    assert_eq!(h.screen.row(0), "1   fn main() {");
    let keyword = h.screen.face_at(0, 4);
    assert!(keyword.bold, "keywords are bold");
    assert_ne!(keyword.fg, h.screen.face_at(0, 7).fg);

    h.keys("C-e RET").type_text("vec![1");
    assert_eq!(h.text(), "fn main() {\n    vec![1]\n}\n");

    // A theme changes the colours of what is on the screen.
    h.keys("C-c t");
    assert_eq!(h.echo(), "Theme: modus-vivendi-tinted");
    assert_ne!(h.screen.face_at(0, 4).fg, keyword.fg);
    assert_ne!(h.screen.face_at(0, 4).bg, keyword.bg);

    // So does changing a face or the palette.
    let dark = h.screen.face_at(0, 4);
    h.eval("(set-face! 'keyword 'fg \"#123456\" 'bold #f)");
    let changed = h.screen.face_at(0, 4);
    assert!(!changed.bold);
    assert_ne!(changed.fg, dark.fg);
    h.eval("(set-face! 'keyword 'fg 'keyword 'bold #t)");
    h.eval("(set-palette-overrides! '((keyword red-intense)))");
    assert_ne!(h.screen.face_at(0, 4).fg, dark.fg);
    h.eval("(set-palette-overrides! '())");
    assert_eq!(h.screen.face_at(0, 4), dark);
}

#[test]
fn lisp_files_can_have_paredit_from_a_hook() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("init.scm");
    std::fs::write(&file, "").unwrap();
    let mut h = Harness::new(70, 8);
    h.eval("(add-hook! 'scheme-mode-hook (lambda () (enable-mode! 'paredit-mode)))");
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    assert!(
        h.mode_line().ends_with("(Scheme Paredit)"),
        "{}",
        h.mode_line()
    );
    h.type_text("(define (f x)").keys("RET").type_text("(* x x");
    assert_eq!(h.text(), "(define (f x)\n  (* x x))");
    h.keys("M-x").type_text("paredit-mode").keys("RET");
    assert_eq!(h.echo(), "Paredit mode disabled");
    h.keys("M->").type_text("(");
    assert_eq!(h.text(), "(define (f x)\n  (* x x))(");
}

#[test]
fn snippets_and_formatters_are_set_up_from_scheme() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-snippets 'text-mode
             `((sig "-- " (p "name") n ,(lambda () (string-append "sent " "today")) q)))
           (define-formatter 'upper "tr" '("a-z" "A-Z"))
           (format-on-save! 'text-mode 'upper)"#,
    );
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    assert_eq!(h.eval("(option 'formatter)"), "upper");

    // The procedure in the template is called when the snippet expands.
    h.type_text("sig").keys("M-+");
    assert_eq!(h.text(), "-- name\nsent today");
    h.type_text("me").keys("TAB").type_text("!");
    assert_eq!(h.text(), "-- me\nsent today!");

    h.keys("C-x C-s");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "-- ME\nSENT TODAY!"
    );
    assert_eq!(h.text(), "-- ME\nSENT TODAY!");
}

#[test]
fn minor_modes_show_in_the_mode_line() {
    let mut h = Harness::new(70, 8);
    h.eval(r#"(define-minor-mode ruler-mode "Ruler" "Pretend to show a ruler.")"#);
    h.keys("M-x").type_text("ruler-mode").keys("RET");
    assert_eq!(h.echo(), "Ruler mode enabled");
    assert_eq!(h.mode_line(), " --  *scratch*   L1 C0  (Fundamental Ruler)");
    h.keys("M-x").type_text("ruler-mode").keys("RET");
    assert_eq!(h.mode_line(), " --  *scratch*   L1 C0  (Fundamental)");
}

#[test]
fn post_command_hook_runs_once_per_command() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define count 0)
           (add-hook! 'post-command-hook (lambda () (set! count (+ count 1))))"#,
    );
    h.type_text("abc").keys("C-b C-x 2");
    assert_eq!(h.eval("count"), "5");
    h.keys("C-/");
    assert_eq!(
        h.text(),
        "",
        "hook runs do not split the undo group of typed text"
    );
}

#[test]
fn after_save_hook_runs_after_saving() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.txt");
    let mut h = Harness::new(70, 8);
    h.eval(r#"(add-hook! 'after-save-hook (lambda () (log-message (string-append "saved " (buffer-name)))))"#);
    h.eval(&format!("(find-file {:?})", path.to_str().unwrap()));
    assert_eq!(h.mode_line(), " --  saved.txt   L1 C0  (Text)");
    h.type_text("data").keys("C-x C-s");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "data");
    assert_eq!(
        h.eval(r#"(buffer-string "*Messages*")"#),
        "\"saved saved.txt\\n\""
    );
}

#[test]
fn before_save_hook_changes_what_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.txt");
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(add-hook! 'before-save-hook
             (lambda () (save-excursion (goto-char (point-max)) (insert "\n"))))"#,
    );
    h.eval(&format!("(find-file {:?})", path.to_str().unwrap()));
    h.type_text("data").keys("C-x C-s");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "data\n");
    assert_eq!(h.mode_line(), " --  saved.txt   L1 C4  (Text)");
    assert!(h.echo().starts_with("Wrote "), "{}", h.echo());
}

#[test]
fn before_save_hook_that_fails_does_not_stop_the_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.txt");
    let mut h = Harness::new(70, 8);
    h.eval(r#"(add-hook! 'before-save-hook (lambda () (error "no good")))"#);
    h.eval(&format!("(find-file {:?})", path.to_str().unwrap()));
    h.type_text("data").keys("C-x C-s");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "data");
    assert_eq!(h.echo(), "Saved, but before-save-hook failed: no good");
}

#[test]
fn save_hooks_run_in_the_buffer_that_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (dir.path().join("one.txt"), dir.path().join("two.txt"));
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(add-hook! 'before-save-hook
             (lambda () (goto-char (point-max)) (insert " in " (buffer-name))))
           (add-hook! 'after-save-hook
             (lambda () (log-message (string-append "saved " (buffer-name)))))"#,
    );
    h.eval(&format!("(find-file {:?})", one.to_str().unwrap()));
    h.type_text("1");
    h.eval(&format!("(find-file {:?})", two.to_str().unwrap()));
    h.type_text("2");
    h.eval(r#"(switch-to-buffer "*scratch*")"#);
    h.keys("C-x s");
    assert_eq!(std::fs::read_to_string(&one).unwrap(), "1 in one.txt");
    assert_eq!(std::fs::read_to_string(&two).unwrap(), "2 in two.txt");
    assert_eq!(h.mode_line(), " --  *scratch*   L1 C0  (Fundamental)");
    let log = h.eval(r#"(buffer-string "*Messages*")"#);
    assert!(log.contains("saved one.txt"), "{log}");
    assert!(log.contains("saved two.txt"), "{log}");
}

#[test]
fn init_file_errors_are_reported_and_earlier_forms_take_effect() {
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.scm");
    std::fs::write(
        &init,
        "(global-set-key \"C-c i\" 'forward-char)\n(this-is-not-defined)\n",
    )
    .unwrap();

    let mut h = Harness::new(70, 8);
    let error = h.session.load_file(&init).unwrap_err();
    assert!(
        error.summary.contains("this-is-not-defined"),
        "{}",
        error.summary
    );
    h.redisplay();
    assert!(h.echo().starts_with("Error in "), "{}", h.echo());
    assert!(
        h.session
            .load_file(&dir.path().join("missing.scm"))
            .is_err()
    );
}

#[test]
fn the_scheme_test_suite_passes() {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../../runtime/tests/core.scm");
    let mut h = Harness::new(70, 8);
    h.session
        .load_file(std::path::Path::new(tests))
        .unwrap_or_else(|e| panic!("{}", e.report));
    let result = h.eval("(run-tests)");
    assert_eq!(result, "(26)", "failures are listed after the pass count");
    assert_eq!(h.mode_line(), " --  *scratch*   L1 C0  (Fundamental)");
}

#[test]
fn failing_scheme_tests_are_reported_by_name() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(deftest passes (check-equal? 1 1))
           (deftest fails (insert "x") (check-equal? (buffer-string) "y"))
           (deftest raises (car 5))"#,
    );
    let result = h.eval("(run-tests)");
    assert!(result.starts_with("(1 (fails "), "{result}");
    assert!(result.contains("check-equal? failed"), "{result}");
    assert!(result.contains("(raises "), "{result}");
}

#[test]
fn the_example_init_file_loads_and_its_commands_work() {
    let init = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/init.scm");
    let mut h = Harness::new(70, 8);
    h.session
        .load_file(std::path::Path::new(init))
        .unwrap_or_else(|e| panic!("{}", e.report));
    h.redisplay();

    h.type_text("value 255")
        .keys("M-x")
        .type_text("decimal-to-hex")
        .keys("TAB RET");
    assert_eq!(h.text(), "value ff");
    h.keys("M-x")
        .type_text("hexadecimal-to-dec")
        .keys("TAB RET");
    assert_eq!(h.echo(), "Hex ff is 255");
    h.keys("C-w C-w");
    assert_eq!(
        h.text(),
        "",
        "C-w kills words backward when there is no region"
    );
    // A prefix argument given before M-x is the command's.
    h.keys("C-u M-x").type_text("copyright-sm6wjm").keys("RET");
    assert!(
        h.text().starts_with("# Copyright (c) Albin Stigo 20"),
        "{}",
        h.text()
    );
    h.keys("C-a C-k M-x")
        .type_text("copyright-sm6wjm")
        .keys("RET");
    assert!(
        h.text().starts_with("# Copyright (c) SM6WJM 20"),
        "{}",
        h.text()
    );
    // The line is 27 columns long, so with the init file's tab-width of 4
    // the next tab stop is column 28. With the default of 8 it would be 32.
    h.paste_tab();
    assert_eq!(h.screen.row(0).find('x'), Some(28));
}

#[test]
fn scheme_commands_can_offer_candidates() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (pick-colour)
             "Choose a colour and insert it."
             (insert (completing-read "Colour: "
                                      (list "red" (list "green" "like grass") "blue")
                                      'colour)))
           (global-set-key "C-c p" 'pick-colour)"#,
    );
    h.keys("C-c p");
    // The frame has eight rows, so five are left for candidates.
    assert_eq!(h.screen.row(2), "1/3 Colour:");
    assert_eq!(h.screen.row(4), "green  like grass");
    h.type_text("gr").keys("RET");
    assert_eq!(h.text(), "green");
    h.keys("C-c p").type_text("purple").keys("RET");
    assert_eq!(
        h.text(),
        "greenpurple",
        "text that matches nothing is returned as typed"
    );
}

/// A waiting command that is abandoned still does what it has promised to do
/// on its way out.
#[test]
fn quitting_a_prompt_runs_the_cleanup_of_the_waiting_command() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define trail '())
           (define-command (careful)
             "Ask, and tidy up whatever happens."
             (unwind-protect
               (guard (e (#t (set! trail (cons 'caught-as-an-error trail))))
                 (insert (read-string "Word: ")))
               (set! trail (cons 'tidied trail))))
           (global-set-key "C-c a" 'careful)"#,
    );
    h.keys("C-c a").type_text("abc").keys("C-g");
    assert_eq!(h.echo(), "Quit");
    assert_eq!(h.eval("trail"), "(tidied)");
    assert_eq!(h.eval("(%waiting-count)"), "0");
    h.keys("C-c a").type_text("abc").keys("RET");
    assert_eq!(h.text(), "abc");
    assert_eq!(h.eval("trail"), "(tidied tidied)");
}

#[test]
fn evaluated_text_can_wait_and_goes_on_afterwards() {
    let mut h = Harness::new(70, 8);
    // As a program outside the editor would ask: the answer comes at once,
    // and the rest runs when the user has answered.
    let result = h
        .session
        .eval("(define word (read-string \"Word: \"))\n(insert word)\n(insert \"!\" (read-string \"More: \"))\n(insert \".\")")
        .unwrap();
    assert_eq!(result, "");
    h.redisplay();
    assert_eq!(h.echo(), "Word:");
    h.type_text("abc").keys("RET");
    // The next question is open already, with the first answer put in.
    assert_eq!(h.echo(), "More:");
    assert_eq!(h.screen.row(0), "abc");
    h.type_text("def").keys("RET");
    assert_eq!(h.text(), "abc!def.");
    assert_eq!(h.eval("(%waiting-count)"), "0");
    // An error in what follows is placed in the text as it was given.
    h.session
        .eval("(read-string \"Again: \")\n\n(car 5)")
        .unwrap();
    h.redisplay();
    h.keys("RET");
    assert_eq!(h.echo(), "car: expected a pair, got 5");
    assert!(
        h.eval("(buffer-string \"*Messages*\")")
            .contains("at eval:3:1")
    );
    // Quitting gives up the rest too.
    h.session
        .eval("(read-string \"Last: \") (insert \"never\")")
        .unwrap();
    h.redisplay();
    h.keys("C-g");
    assert_eq!(h.text(), "abc!def.");
}

#[test]
fn files_of_scheme_are_loaded_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.scm");
    std::fs::write(&path, "(define (triple x) (* 3 x))\n(triple 2)\n").unwrap();
    let mut h = Harness::new(70, 8);
    assert_eq!(
        h.eval(&format!("(load {:?})", path.display().to_string())),
        "6"
    );
    assert_eq!(
        h.eval("(procedure-location triple)"),
        format!("\"{}:1:1\"", path.display())
    );
    // A change to the file takes effect when it is loaded again.
    std::fs::write(&path, "(define (triple x) (list x x x))\n").unwrap();
    h.eval(&format!("(load {:?})", path.display().to_string()));
    assert_eq!(h.eval("(triple 2)"), "(2 2 2)");
    let error = h
        .session
        .eval("(load \"/nonexistent/none.scm\")")
        .unwrap_err();
    assert!(
        error
            .summary
            .contains("read-file: cannot read /nonexistent/none.scm"),
        "{}",
        error.summary
    );
}

#[test]
fn the_editor_can_be_asked_about_itself() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (shout)
             "Insert a loud word."
             (insert "HEY"))"#,
    );
    assert_eq!(
        h.eval("(describe 'shout)"),
        "\"shout is a procedure: (shout)\\nInsert a loud word.\\nDefined at eval:1:1\""
    );
    assert_eq!(
        h.eval("(describe 'point)"),
        "\"point is a procedure built in: (point)\\nPosition of point in the current buffer.\""
    );
    assert_eq!(
        h.eval("(procedure-location add-hook!)"),
        "\"runtime/core/hooks.scm:43:1\""
    );
    assert_eq!(
        h.eval("(describe 'read-string)"),
        "\"read-string is a procedure: (read-string prompt #:optional (initial #f))\\nReads a line in the minibuffer and returns it. The optional argument is\\nthe text the line starts with. With a number in the place of the prompt it\\nis the procedure of any Scheme: that many chars of a port, which is the\\noptional argument, or of the current input port.\\nDefined at runtime/core/prompts.scm:9:1\""
    );
    assert!(
        h.eval("(describe 'define-command)")
            .starts_with("\"define-command is a macro.\\n(define-command (name)"),
        "{}",
        h.eval("(describe 'define-command)")
    );
    // The defaults of optional and keyword parameters show as written.
    assert_eq!(
        h.eval(
            "(define (shown a #:optional (b (+ 1 2)) c #:key (d \"x\") e) \"Test.\" a)
             (car (string-split (describe 'shown) #\\newline))"
        ),
        "\"shown is a procedure: (shown a #:optional (b (+ 1 2)) c #:key (d \\\"x\\\") e)\""
    );
    // Every procedure of the runtime that is meant to be used says what it
    // does.
    assert_eq!(
        h.eval(
            "(filter (lambda (name)
                       (and (procedure? (global-ref name))
                            (not (documentation name))
                            (not (char=? #\\% (string-ref (symbol->string name) 0)))
                            ;; Private to a module: module:%name.
                            (not (string-search (symbol->string name) \":%\"))))
                     (global-names))"
        ),
        "()"
    );
    // What code writes goes to the message log.
    h.eval("(display \"written by display\")");
    assert!(
        h.eval("(buffer-string \"*Messages*\")")
            .contains("written by display")
    );
    // A new definition of something in the runtime is used at once.
    h.eval("(define (message . parts) (insert \"<\" (apply string-append parts) \">\"))");
    h.eval("(define-command (say) \"Say.\" (message \"hi\")) (say)");
    assert_eq!(h.text(), "<hi>");
}

#[test]
fn the_cursor_comes_with_the_colour_that_the_theme_gives_it() {
    use amacs_proto::{Color, DrawOp, InputEvent, Key};
    let mut h = Harness::new(40, 6);
    let cursor_color = |h: &mut Harness| {
        h.session.handle_event(InputEvent::Key(Key::char('x')));
        h.session
            .redisplay()
            .into_iter()
            .find_map(|op| match op {
                DrawOp::Cursor { color, .. } => Some(color),
                _ => None,
            })
            .expect("typing moves the cursor")
    };
    assert_eq!(cursor_color(&mut h), Some(Color::rgb(0xd0, 0x00, 0x00)));
    h.eval("(load-theme 'modus-vivendi)");
    assert_eq!(cursor_color(&mut h), Some(Color::rgb(0xff, 0xff, 0xff)));
}

#[test]
fn output_that_is_taken_across_a_wait_is_that_of_the_code_that_waits() {
    let mut h = Harness::new(60, 10);
    // Code that waits in the middle of what it writes: what it wrote
    // before is there after, chars of several bytes and all.
    h.eval(
        "(define taken #f)
         (define-command (take) \"Take what is written.\"
           (set! taken (with-output-to-string
                         (lambda () (display \"one \") (sleep-for 30) (display \"åäö\")))))",
    );
    h.eval("(call-command 'take)");
    // While it waits, other code writes: that is not taken, and goes
    // where it would have gone.
    assert_eq!(
        h.eval("(with-output-to-string (lambda () (display \"other\")))"),
        "\"other\""
    );
    assert_eq!(h.eval("(output-port? (current-output-port))"), "#t");
    h.wait_until(|h| h.eval("taken") != "#f");
    assert_eq!(h.eval("taken"), "\"one åäö\"");
}

#[test]
fn read_char_and_read_string_read_from_a_port_that_they_are_given() {
    let mut h = Harness::new(60, 10);
    assert_eq!(
        h.eval(
            "(let ((port (open-input-string \"abcdef\")))
               (list (read-char port) (read-string 3 port) (read-string 9 port)
                     (eof-object? (read-char port))))"
        ),
        "(#\\a \"bcd\" \"ef\" #t)"
    );
    assert_eq!(
        h.eval(
            "(parameterize ((current-input-port (open-input-string \"xyz\")))
               (list (read-char) (read-string 2)))"
        ),
        "(#\\x \"yz\")"
    );
    // With a prompt they ask the user, as before.
    h.eval("(define answer #f) (define-command (ask) \"Ask.\" (set! answer (list (read-char \"Which? \") (read-string \"Name: \" \"a\"))))");
    h.eval("(call-command 'ask)");
    assert!(h.echo().starts_with("Which?"), "{}", h.echo());
    h.keys("k");
    h.type_text("b");
    h.keys("RET");
    assert_eq!(h.eval("answer"), "(#\\k \"ab\")");
}

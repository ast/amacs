//! What Scheme code builds on to extend the editor: advice on commands,
//! hooks, other buffers and windows, keys, time and programs.

mod common;

use common::Harness;

#[test]
fn commands_take_advice_whoever_defined_them() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define trail '())
           (define (note x) (set! trail (cons x trail)))
           (add-advice! 'forward-char 'before 'log (lambda () (note 'before)))
           (add-advice! 'forward-char 'after 'log-after (lambda () (note (point))))"#,
    );
    h.paste("abc");
    h.keys("M-< C-f");
    assert_eq!(h.eval("(reverse trail)"), "(before 1)");
    assert_eq!(h.screen.cursor(), Some((0, 1)));
    // Around advice decides whether and how often the command runs.
    h.eval("(add-advice! 'forward-char 'around 'twice (lambda (next) (next) (next)))");
    h.keys("M-< C-f");
    assert_eq!(h.screen.cursor(), Some((0, 2)));
    // By name too, and the prefix argument still reaches the command.
    h.keys("M-< C-u 1 M-x")
        .type_text("forward-char")
        .keys("RET");
    assert_eq!(h.screen.cursor(), Some((0, 2)));
    assert_eq!(
        h.eval("(map car (command-advice 'forward-char))"),
        "(log log-after twice)"
    );
    // Advice under an id replaces what was there; removing gives it back.
    h.eval("(add-advice! 'forward-char 'around 'twice (lambda (next) #f))");
    h.keys("M-< C-f");
    assert_eq!(h.screen.cursor(), Some((0, 0)));
    h.eval("(for-each (lambda (id) (remove-advice! 'forward-char id)) '(twice log log-after))");
    h.eval("(set! trail '())");
    h.keys("M-< C-f");
    assert_eq!(h.screen.cursor(), Some((0, 1)));
    assert_eq!(h.eval("trail"), "()");
    assert_eq!(
        h.eval("(%script-command 'forward-char)"),
        "#f",
        "it is the built-in command again"
    );

    let error = h
        .session
        .eval("(add-advice! 'no-such-command 'before 'x (lambda () #f))")
        .unwrap_err();
    assert_eq!(error.summary, "there is no command named no-such-command");
    let error = h
        .session
        .eval("(add-advice! 'forward-char 'sideways 'x (lambda () #f))")
        .unwrap_err();
    assert!(
        error.summary.starts_with("advice is one of"),
        "{}",
        error.summary
    );
}

#[test]
fn a_command_can_replace_a_built_in_one_and_still_call_it() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (newline)
             "Insert a newline and say so."
             (call-built-in-command 'newline)
             (insert "> "))
           (add-advice! 'newline 'after 'mark (lambda () (insert "!")))"#,
    );
    h.type_text("a").keys("RET");
    assert_eq!(h.text(), "a\n> !");
    // Defining it again keeps the advice.
    h.eval(r#"(define-command (newline) "Plain again." (call-built-in-command 'newline))"#);
    h.keys("RET");
    assert_eq!(h.text(), "a\n> !\n!");
    assert_eq!(
        h.eval("(command-documentation 'newline)"),
        "\"Plain again.\""
    );
}

#[test]
fn hooks_run_before_and_after_every_command() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define trail '())
           (add-hook! 'pre-command-hook (lambda () (set! trail (cons (list 'pre (point)) trail))))
           (add-hook! 'post-command-hook (lambda () (set! trail (cons (list 'post (point)) trail))))"#,
    );
    h.eval("(set! trail '())");
    h.type_text("ab");
    h.keys("C-b");
    assert_eq!(
        h.eval("(reverse trail)"),
        "((pre 0) (post 1) (pre 1) (post 2) (pre 2) (post 1))"
    );
    assert_eq!(h.text(), "ab");
    // Typing is still one undo step, and commands defined in Scheme get
    // the hooks too.
    h.keys("C-/");
    assert_eq!(h.text(), "");
    h.eval(r#"(define-command (hello) "Greet." (insert "hello")) (global-set-key "C-c h" 'hello)"#);
    h.eval("(set! trail '())");
    h.keys("C-c h");
    assert_eq!(h.eval("(reverse trail)"), "((pre 0) (post 5))");
    // The minibuffer works with the hooks on.
    h.keys("M-x").type_text("hello").keys("RET");
    assert_eq!(h.text(), "hellohello");
}

#[test]
fn code_works_in_other_buffers_and_windows() {
    let mut h = Harness::new(70, 12);
    h.paste("here");
    h.eval(r#"(switch-to-buffer "other") (insert "one two") (goto-char 3) (switch-to-buffer "*scratch*")"#);
    assert_eq!(
        h.eval(r#"(with-current-buffer "other" (list (buffer-name) (point) (buffer-string)))"#),
        "(\"other\" 3 \"one two\")"
    );
    assert_eq!(h.eval("(list (buffer-name) (point))"), "(\"*scratch*\" 4)");
    // Edits go to that buffer, and an error on the way does not strand us.
    h.eval(r#"(with-current-buffer "other" (goto-char (point-max)) (insert " three"))"#);
    assert!(
        h.session
            .eval(r#"(with-current-buffer "other" (car 1))"#)
            .is_err()
    );
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
    assert_eq!(h.eval(r#"(buffer-string "other")"#), "\"one two three\"");
    assert_eq!(h.text(), "here");
    assert_eq!(h.screen.row(0), "here", "the window shows what it showed");

    assert_eq!(
        h.eval("(save-excursion (goto-char 0) (insert \">\") (point))"),
        "1"
    );
    assert_eq!(h.eval("(point)"), "4", "where it was, as a position");

    // Windows are numbers; the selected one comes first.
    h.keys("C-x 2");
    h.eval(r#"(switch-to-buffer "other")"#);
    assert_eq!(h.eval("(length (window-list))"), "2");
    assert_eq!(
        h.eval("(map window-buffer (window-list))"),
        "(\"other\" \"*scratch*\")"
    );
    assert_eq!(
        h.eval("(with-selected-window (cadr (window-list)) (list (buffer-name) (window-start) (window-end)))"),
        "(\"*scratch*\" 0 5)"
    );
    assert_eq!(h.eval("(buffer-name)"), "\"other\"");
    h.eval("(select-window (cadr (window-list)))");
    assert_eq!(h.eval("(buffer-name)"), "\"*scratch*\"");
    let error = h.session.eval("(select-window 12345)").unwrap_err();
    assert_eq!(error.summary, "select-window: There is no window 12345");
}

#[test]
fn commands_wait_for_keys_time_and_programs() {
    let mut h = Harness::new(70, 8);
    h.eval(
        r#"(define-command (ask-key)
             "Insert the name of the next key."
             (insert "[" (read-key "Key: ") "]"))
           (global-set-key "C-c k" 'ask-key)"#,
    );
    h.keys("C-c k");
    assert_eq!(h.echo(), "Key:");
    h.keys("C-x");
    assert_eq!(h.text(), "[C-x]");
    h.keys("C-c k RET");
    assert_eq!(h.text(), "[C-x][RET]");
    h.keys("C-c k C-g");
    assert_eq!(h.echo(), "Quit");
    assert_eq!(h.eval("(%waiting-count)"), "0");

    // Time passes without the editor standing still.
    h.eval(
        r#"(define-command (later)
             "Insert after a moment."
             (sleep-for 30)
             (insert "late"))
           (global-set-key "C-c l" 'later)"#,
    );
    h.keys("C-c l");
    h.type_text("x");
    assert_eq!(h.text(), "[C-x][RET]x", "typing goes on meanwhile");
    h.wait_until(|h| h.text().ends_with("late"));

    // Programs run beside the editor and hand back what they wrote.
    h.eval(
        r#"(define result #f)
           (define-command (run)
             "Run some programs."
             (set! result
                   (list (run-process "sh" '("-c" "cat; echo err >&2; exit 3") "in")
                         (process-lines "printf" "a\nb\n")
                         (car (run-process "/nonexistent/program" '()))
                         (guard (e (#t (error-object-message e))) (process-lines "false")))))
           (global-set-key "C-c r" 'run)"#,
    );
    h.keys("C-c r");
    h.wait_until(|h| h.eval("result") != "#f");
    assert_eq!(
        h.eval("result"),
        "((3 \"in\" \"err\\n\") (\"a\" \"b\") #f \"false failed: \")"
    );
}

#[test]
fn buttons_of_the_pointer_are_keys_that_scheme_binds() {
    let mut h = Harness::new(60, 10);
    h.paste("one two three\nfour five six\n");
    h.eval(
        r#"(define seen '())
           (define (note what)
             (set! seen (cons (list what (mouse-press-position) (mouse-position)
                                    (mouse-modifiers))
                              seen)))
           (define-command (my-menu) "Note a press." (note 'press))
           (define-command (my-drag) "Note a movement." (note 'motion))
           (define-command (my-drop) "Note a letting go." (note 'drop))
           (define-major-mode pointer-mode #f "Pointer" "A mode with keys for the pointer.")
           (define-key 'pointer-mode "<mouse-3>" 'my-menu)
           (define-key 'pointer-mode "<motion-mouse-3>" 'my-drag)
           (define-key 'pointer-mode "<drag-mouse-3>" 'my-drop)
           (pointer-mode)"#,
    );
    h.press("M-<mouse-3>", 4, 0);
    // With modifiers that have no binding of their own, it is the press.
    let w = h.eval("(selected-window)");
    assert_eq!(h.eval("seen"), format!("((press ({w} 4) ({w} 4) (meta)))"));
    h.drag_to(5, 1)
        .release(5, 1, amacs_proto::Mods::CTRL | amacs_proto::Mods::SHIFT);
    assert_eq!(
        h.eval("(reverse seen)"),
        format!(
            "((press ({w} 4) ({w} 4) (meta)) (motion ({w} 4) ({w} 19) ()) \
             (drop ({w} 4) ({w} 19) (control shift)))"
        )
    );
    // A button let go where it was pressed is no drag, and the main
    // button still does what it does everywhere.
    h.eval("(set! seen '())");
    h.press("<mouse-3>", 4, 0)
        .release(4, 0, amacs_proto::Mods::empty());
    assert_eq!(h.eval("(length seen)"), "1");
    h.press("<double-mouse-1>", 5, 1);
    assert_eq!(h.eval("(buffer-substring (mark) (point))"), "\"five\"");
    assert_eq!(h.eval("(key-binding \"<mouse-1>\")"), "mouse-set-point");
}

#[test]
fn what_is_typed_while_a_command_runs_a_program_waits_for_the_command() {
    let mut h = Harness::new(60, 10);
    h.eval(
        r#"(define-command (slow-question)
             "Run a program, then ask for a key and insert it."
             (run-process "sh" '("-c" "sleep 0.3"))
             (insert "<" (read-key "Which? ") ">"))
           (define-command (slow-switch)
             "Run a program, then show another buffer."
             (run-process "sh" '("-c" "sleep 0.3"))
             (switch-to-buffer "elsewhere"))
           (define-command (slow-in-the-background)
             "Run a program that nothing waits for, then say so."
             (release-input!)
             (run-process "sh" '("-c" "sleep 0.3"))
             (message "done in the background"))
           (global-set-key "C-c q" 'slow-question)
           (global-set-key "C-c s" 'slow-switch)
           (global-set-key "C-c b" 'slow-in-the-background)"#,
    );
    // The key after the command is the answer to its question, though it
    // was typed before the question was there; what follows is text.
    h.keys("C-c q").type_text("xy");
    assert_eq!(h.text(), "", "nothing yet: the program runs");
    h.wait_until(|h| h.text() == "<x>y");

    // What is typed for the buffer that a command will show goes there.
    h.keys("C-c s").type_text("there");
    h.wait_until(|h| h.mode_line().contains("elsewhere"));
    assert_eq!(h.text(), "there");
    h.eval(r#"(switch-to-buffer "*scratch*")"#);
    assert_eq!(h.text(), "<x>y");

    // C-g stops the waiting: the command is left and what was typed for
    // it is dropped.
    h.keys("C-c q").type_text("z").keys("C-g");
    assert_eq!(h.echo(), "Quit");
    std::thread::sleep(std::time::Duration::from_millis(500));
    h.type_text("w");
    assert_eq!(h.text(), "<x>yw");

    // A command that lets go of the input does not hold it up.
    h.keys("C-c b").type_text("!");
    assert_eq!(h.text(), "<x>yw!");
    h.wait_until(|h| h.echo() == "done in the background");

    // Code that is no command holds nothing up either.
    h.eval(r#"(begin (run-process "sh" '("-c" "sleep 0.3")) (message "evaluated"))"#);
    h.type_text("?");
    assert_eq!(h.text(), "<x>yw!?");
    h.wait_until(|h| h.echo() == "evaluated");
}

#[test]
fn code_can_put_text_on_the_mode_line_of_a_buffer() {
    let mut h = Harness::new(80, 24);
    h.eval(r#"(set-mode-line-text! "[at work]")"#);
    assert!(
        h.mode_line().contains("(Fundamental) [at work]"),
        "{}",
        h.mode_line()
    );
    assert_eq!(h.eval("(mode-line-text)"), "\"[at work]\"");
    // It belongs to the buffer, and goes when asked.
    h.eval(r#"(switch-to-buffer "other")"#);
    assert!(!h.mode_line().contains("at work"), "{}", h.mode_line());
    h.eval(r#"(switch-to-buffer "*scratch*") (set-mode-line-text! #f)"#);
    assert!(!h.mode_line().contains("at work"), "{}", h.mode_line());
}

#[test]
fn the_windows_that_show_a_buffer_are_found() {
    let mut h = Harness::new(80, 24);
    assert_eq!(
        h.eval("(equal? (buffer-windows) (list (selected-window)))"),
        "#t"
    );
    h.keys("C-x 2");
    assert_eq!(h.eval("(length (buffer-windows \"*scratch*\"))"), "2");
    h.eval(r#"(switch-to-buffer "other")"#);
    assert_eq!(h.eval("(length (buffer-windows \"*scratch*\"))"), "1");
    assert_eq!(
        h.eval("(equal? (buffer-windows \"other\") (list (selected-window)))"),
        "#t"
    );
}

#[test]
fn records_and_hash_tables_go_through_the_editor_as_themselves() {
    let mut h = Harness::new(60, 8);
    h.eval(
        r#"(define-record-type point (make-point x y) point? (x point-x) (y point-y set-point-y!))
           (define table (make-hash-table))
           (hash-table-set! table 'a 1)
           (define p (make-point 1 2))
           (define-option 'my-table #f "A table, for the test.")
           (define-option 'my-point #f "A record, for the test.")
           (set-option! 'my-table table)
           (set-local! 'my-point p)"#,
    );
    // The same objects come back, not copies: a change made to one after
    // it went in shows in what comes out.
    h.eval("(hash-table-set! table 'b 2) (set-point-y! p 5)");
    assert_eq!(h.eval("(eq? (option 'my-table) table)"), "#t");
    assert_eq!(h.eval("(hash-table-ref (option 'my-table) 'b)"), "2");
    assert_eq!(h.eval("(eq? (option 'my-point) p)"), "#t");
    assert_eq!(h.eval("(point-y (option 'my-point))"), "5");
    // They live as long as the editor holds them, through collections,
    // which enough garbage brings about.
    h.eval(
        "(set! table #f) (set! p #f)
         (do ((i 0 (+ i 1))) ((= i 300000)) (list i i i))",
    );
    assert_eq!(h.eval("(hash-table-ref (option 'my-table) 'a)"), "1");
    assert_eq!(h.eval("(point? (option 'my-point))"), "#t");
}

#[test]
fn markers_move_with_the_text_around_them() {
    let mut h = Harness::new(60, 8);
    h.paste("hello world");
    h.eval(
        r#"(goto-char 6)
           (define m (point-marker))
           (define after (copy-marker 6 #t))
           (goto-char 0)
           (insert ">> ")"#,
    );
    // Text before a marker moves it on.
    assert_eq!(h.eval("(marker-position m)"), "9");
    assert_eq!(h.eval("(marker? m)"), "#t");
    assert_eq!(h.eval("(marker? 9)"), "#f");
    assert_eq!(h.eval("m"), "#<marker>");
    // Text inserted exactly at a marker goes after it, or before it for
    // one that advances.
    h.eval("(goto-char m) (insert \"big \")");
    assert_eq!(
        h.eval("(list (marker-position m) (marker-position after))"),
        "(9 13)"
    );
    assert_eq!(h.eval("(marker-advances? after)"), "#t");
    // A deletion around it takes it to where the deletion was.
    h.eval("(delete-region 7 11)");
    assert_eq!(h.eval("(marker-position m)"), "7");
    // A marker is a position wherever one is asked for.
    h.eval("(goto-char after)");
    assert_eq!(h.eval("(point)"), h.eval("(marker-position after)"));
    assert_eq!(h.eval("(marker-buffer m)"), h.eval("(buffer-name)"));

    // A copy is a marker of its own.
    h.eval("(define copy (copy-marker m)) (set-marker! copy 0)");
    assert_eq!(
        h.eval("(list (marker-position m) (marker-position copy))"),
        "(7 0)"
    );

    // In another buffer it is not a position of this one, and it can be
    // moved there.
    h.eval(r#"(switch-to-buffer "other") (insert "abc")"#);
    let error = h.session.eval("(goto-char m)").unwrap_err();
    assert!(
        error.summary.contains("marker of another buffer"),
        "{}",
        error.summary
    );
    h.eval(r#"(set-marker! m 1 "other")"#);
    assert_eq!(
        h.eval("(list (marker-buffer m) (marker-position m))"),
        r#"("other" 1)"#
    );
    h.eval("(goto-char 0) (insert \"X\")");
    assert_eq!(h.eval("(marker-position m)"), "2");

    // When its buffer is gone, so is its place.
    h.eval(r#"(kill-buffer "other")"#);
    assert_eq!(
        h.eval("(list (marker-position m) (marker-buffer m))"),
        "(#f #f)"
    );

    // Markers that nothing holds are let go of, and those that are held
    // stay through collections.
    h.eval(
        "(do ((i 0 (+ i 1))) ((= i 2000)) (point-marker))
         (do ((i 0 (+ i 1))) ((= i 300000)) (list i i i))
         (point-marker)",
    );
    assert_eq!(h.eval("(integer? (marker-position after))"), "#t");
}

#[test]
fn a_marker_that_the_editor_gives_back_is_the_marker_that_it_was_given() {
    let mut h = Harness::new(70, 8);
    h.eval("(define-option 'kept-place #f \"A place that code keeps.\")");
    h.paste("some text");
    h.eval("(define m (point-marker)) (define other (point-marker))");
    h.eval("(set-local! 'kept-place m)");
    // A new object to Scheme each time, and the same marker: it is where
    // the first one is, also after that one is moved.
    assert_eq!(
        h.eval("(list (eq? (option 'kept-place) m) (eqv? (option 'kept-place) m) (equal? (option 'kept-place) m))"),
        "(#f #t #t)"
    );
    assert_eq!(h.eval("(equal? (option 'kept-place) other)"), "#f");
    assert_eq!(
        h.eval("(equal? (list 1 (option 'kept-place)) (list 1 m))"),
        "#t"
    );
    assert_eq!(
        h.eval("(and (member (option 'kept-place) (list other m)) #t)"),
        "#t"
    );
    h.eval("(set-marker! m 2)");
    assert_eq!(h.eval("(marker-position (option 'kept-place))"), "2");
}

#[test]
fn numbers_that_the_editor_cannot_use_are_said_and_not_cut_short() {
    let mut h = Harness::new(70, 8);
    h.paste("some text");
    // A position is an integer of 64 bits: a larger one, a fraction and a
    // complex number are errors, not a place that they are near to.
    for (source, part) in [
        ("(goto-char (expt 10 30))", "must be an integer"),
        ("(goto-char 1/2)", "must be an integer"),
        ("(goto-char +i)", "cannot use"),
        ("(buffer-substring 0 (expt 2 70))", "must be an integer"),
    ] {
        let error = h.session.eval(source).expect_err(source);
        assert!(error.report.contains(part), "{source}: {}", error.report);
    }
    assert_eq!(h.eval("(point)"), "9", "point is where it was");
    // What fits is taken, whatever way it was worked out.
    h.eval("(goto-char (- (expt 10 30) (- (expt 10 30) 4)))");
    assert_eq!(h.eval("(point)"), "4");
    h.eval("(goto-char (/ 6 3))");
    assert_eq!(h.eval("(point)"), "2");
}

//! What must end, with a result or an error, and not take the program
//! that embeds the interpreter with it: data that holds itself, counts
//! that are mistakes, nesting without end.

mod common;
use common::run;

const CIRCLE: &str = "(define (circle . items) (set-cdr! (last-pair items) items) items)";

#[test]
fn json_of_data_that_holds_itself_is_an_error() {
    assert!(
        run("(define v (vector 0)) (vector-set! v 0 v) (json-encode v)")
            .contains("nested more than 1000 deep")
    );
    assert!(
        run("(define a (list (cons 'k 1))) (set-cdr! (car a) a) (json-encode a)")
            .contains("nested more than 1000 deep")
    );
    assert!(
        run(
            "(define (nest n v) (if (= n 0) v (nest (- n 1) (vector v))))
             (json-encode (nest 20000 1))"
        )
        .contains("nested more than 1000 deep")
    );
    assert_eq!(
        run(
            "(define (nest n v) (if (= n 0) v (nest (- n 1) (vector v))))
             (string-length (json-encode (nest 900 1)))"
        ),
        "1801"
    );
}

#[test]
fn equal_ends_for_data_that_holds_itself() {
    // Two circles of their own, of the same length and of lengths that
    // only meet after several turns.
    assert_eq!(
        run(&format!(
            "{CIRCLE} (list (equal? (circle 1 2 3) (circle 1 2 3))
                            (equal? (circle 1 2 3) (circle 1 2 3 1 2 3))
                            (equal? (circle 1 2 3) (circle 1 2 4))
                            (equal? (circle 1 2) (circle 1 2 1)))"
        )),
        "(#t #t #f #f)"
    );
    // Each its own first item, and vectors that hold themselves.
    assert_eq!(
        run("(define a (list 1)) (set-car! a a)
             (define b (list 1)) (set-car! b b)
             (define v (vector 1 0)) (vector-set! v 1 v)
             (define w (vector 1 0)) (vector-set! w 1 w)
             (define x (vector 2 0)) (vector-set! x 1 x)
             (list (equal? a b) (equal? v w) (equal? v x))"),
        "(#t #t #f)"
    );
    // Long data that does not hold itself is compared to its end.
    assert_eq!(
        run("(define a (iota 300000)) (define b (iota 300000))
             (define c (append (iota 299999) '(0)))
             (list (equal? a b) (equal? a c))"),
        "(#t #f)"
    );
}

#[test]
fn searches_of_a_list_that_goes_round_end() {
    for (form, message) in [
        ("(memq 'x c)", "memq: expected a list"),
        ("(memv 9 c)", "memv: expected a list"),
        ("(member 9 c)", "member: expected a list"),
        ("(last-pair c)", "last-pair: expected a list that ends"),
    ] {
        let result = run(&format!("{CIRCLE} (define c (circle 1 2 3)) {form}"));
        assert!(result.contains(message), "{form}: {result}");
    }
    for form in ["(assq 'x c)", "(assv 9 c)", "(assoc 9 c)"] {
        let result = run(&format!(
            "{CIRCLE} (define c (circle '(a . 1) '(b . 2))) {form}"
        ));
        assert!(
            result.contains("expected a list of pairs"),
            "{form}: {result}"
        );
    }
    // What is there is found, and a count of many turns is where the
    // steps left over lead.
    assert_eq!(
        run(&format!(
            "{CIRCLE} (define c (cons 0 (circle 1 2 3)))
             (list (car (memq 2 c)) (list-ref c 100000000000) (car (list-tail c 100000000001))
                   (list-ref c 3) (list-ref c 4))"
        )),
        "(2 1 2 3 1)"
    );
    assert!(run("(list-tail '(1 2 3) 100000000000)").contains("the list is too short"));
    assert!(run("(list-ref '(1 2 3) 100000000000)").contains("the list is too short"));
}

#[test]
fn a_width_that_is_a_mistake_is_an_error() {
    assert!(run("(string-pad-left \"a\" 100000000000)").contains("more than can be made at once"));
    assert!(run("(string-pad-right \"a\" 100000000000)").contains("more than can be made at once"));
    assert_eq!(run("(string-pad-left \"ab\" 4)"), "\"  ab\"");
}

#[test]
fn apply_needs_a_procedure_and_a_list() {
    assert!(run("(apply '())").contains("apply"));
    assert!(run("(apply (list + 1 2))").starts_with("error:"));
    assert_eq!(run("(apply + '())"), "0");
}

#[test]
fn coroutines_that_each_resume_a_new_one_come_to_an_error() {
    let result = run(
        "(define (nest) (coroutine-resume (make-coroutine (lambda () (nest)))))
         (nest)",
    );
    assert!(
        result.contains("coroutines wait for each other"),
        "{result}"
    );
    // The error can be caught, and the machine goes on after it.
    assert_eq!(
        run("(define (nest n)
               (if (= n 0) 'bottom (coroutine-resume (make-coroutine (lambda () (nest (- n 1)))))))
             (list (guard (e (#t 'caught)) (nest 20000)) (nest 5000)
                   (coroutine-resume (make-coroutine (lambda () 'after))))"),
        "(caught bottom after)"
    );
}

#[test]
fn numbers_in_patterns_are_matched_as_equal_does() {
    assert_eq!(
        run(
            "(define-syntax m (syntax-rules () ((_ 1/3) 'third) ((_ 0.0) 'zero)
                                 ((_ +nan.0) 'nan) ((_ x) 'other)))
             (list (m 1/3) (m 2/6) (m 2/3) (m 0.0) (m -0.0) (m +nan.0))"
        ),
        "(third third other zero other nan)"
    );
}

#[test]
fn too_many_calls_under_a_handler_come_to_the_guard_and_the_afters() {
    assert_eq!(
        run("(define log '())
             (define result
               (guard (e (#t 'caught))
                 (dynamic-wind
                   (lambda () #f)
                   (lambda ()
                     (with-exception-handler
                       (lambda (e) 'handled)
                       (lambda () (let loop ((n 0)) (+ 1 (loop (+ n 1)))))))
                   (lambda () (set! log (cons 'after log))))))
             (list result log
                   ;; And the machine is whole after it.
                   (with-exception-handler (lambda (e) 10) (lambda () (+ 1 (raise-continuable 'x)))))"),
        "(caught (after) 11)"
    );
}

/// Runs a program and sets the request to stop after a while, as the
/// editor does for C-g. What the program came to, and how long it took.
fn interrupted_after(source: &str, millis: u64) -> (String, std::time::Duration) {
    let mut vm = amacs_scheme::Vm::new();
    let stop = vm.interrupt_handle();
    let started = std::time::Instant::now();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(millis));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let result = common::run_in(&mut vm, source);
    timer.join().expect("the timer ends");
    (result, started.elapsed())
}

#[test]
fn long_arithmetic_can_be_interrupted() {
    for source in [
        "(rationalize (/ (expt 3 600000) (expt 7 350000)) (/ 1 (expt 10 300000)))",
        "(let loop () (expt (+ (expt 3 600000) 1) 1/1001) (loop))",
    ] {
        let (result, took) = interrupted_after(source, 200);
        assert!(result.contains("interrupted"), "{source}: {result}");
        assert!(took.as_secs() < 20, "{source} took {took:?}");
    }
}

#[test]
fn roots_of_long_numbers_are_exact_where_there_is_one() {
    assert_eq!(
        run(
            "(list (expt (expt 7 3000) 1/1000) (expt (expt 12345678901234567890 77) 1/77)
                   (expt (/ (expt 2 900) (expt 3 600)) 1/300) (expt 8 2/3) (expt 1 1/4000000000)
                   (exact? (expt (+ (expt 7 3000) 1) 1/1000))
                   (expt 2 1/4000000000) (expt 1000000 1/3) (expt 999999 1/3))"
        ),
        "(343 12345678901234567890 8/9 4 1 #f 1.0000000001732867 100 99.99996666665552)"
    );
}

#[test]
fn powers_and_roots_of_negative_numbers_beyond_the_floats() {
    assert_eq!(
        run(
            "(list (expt (- (* 2 (expt 10 400))) 1/2) (expt (- (expt 10 400)) 0.5)
                   (expt (- (expt 10 400)) 0.0) (expt (- (/ 1 (expt 10 400))) 3.0))"
        ),
        "(+1.414213562373095e+200i +1.0e+200i 1.0 -0.0)"
    );
    // A third of a half turn.
    let third = run("(let ((z (expt (- (expt 10 400)) 1/3)))
                       (list (round (/ (real-part z) 1e130)) (round (/ (imag-part z) 1e130))))");
    assert_eq!(third, "(1077.0 1866.0)");
}

#[test]
fn whole_division_of_floats_near_their_end() {
    assert_eq!(
        run(
            "(list (call-with-values (lambda () (floor/ 1.7e308 -1e308)) list)
                   (floor-quotient 1.5e308 -1e308)
                   (call-with-values (lambda () (floor/ -1.7e308 1e308)) list)
                   (call-with-values (lambda () (truncate/ 1.7e308 -1e308)) list)
                   (call-with-values (lambda () (floor/ 7. -2.)) list))"
        ),
        "((-2.0 -3.000000000000001e+307) -2.0 (-2.0 3.000000000000001e+307) (-1.0 6.999999999999999e+307) (-4.0 -1.0))"
    );
    assert!(run("(quotient (expt 10 400) 2.)").contains("too large for a float"));
    assert!(run("(modulo (expt 10 400) 7.)").contains("too large for a float"));
    assert!(run("(floor/ 5. +inf.0)").contains("expected integers"));
}

#[test]
fn inverse_functions_of_complex_numbers_small_and_large() {
    assert_eq!(
        run(
            "(list (asin 1e-20+1e-20i) (atan 1e-20+1e-20i) (imag-part (acos 1e-20+1e-20i))
                   (asin 2) (acos 2)
                   (round (imag-part (asin 1e200))) (round (imag-part (acos -1e200)))
                   (sqrt (make-rectangular 1 +inf.0)) (angle -0.0) (angle 0.0) (angle 0))"
        ),
        "(1.0e-20+1.0e-20i 1.0e-20+1.0e-20i -1.0e-20 1.5707963267948966-1.3169578969248166i \
         +1.3169578969248166i -461.0 -461.0 +inf.0+inf.0i 3.141592653589793 0.0 0)"
    );
    // The same within a few last places as the functions of real numbers
    // where those are defined, and back from the forward functions.
    assert_eq!(
        run("(define (near? a b) (< (magnitude (- a b)) 1e-12))
             (define zs (list 0.5+0.25i -0.5+2i 3-0.1i -2-3i 0.001+0.001i))
             (list (every (lambda (z) (near? (sin (asin z)) z)) zs)
                   (every (lambda (z) (near? (cos (acos z)) z)) zs)
                   (every (lambda (z) (near? (tan (atan z)) z)) zs)
                   (near? (atan 1+0.000000000001i) (atan 1)))"),
        "(#t #t #t #t)"
    );
}

#[test]
fn logarithms_to_a_base_that_is_none() {
    assert!(run("(log 5 0)").contains("the base cannot be an exact 0 or 1"));
    assert!(run("(log 2 1)").contains("the base cannot be an exact 0 or 1"));
    assert_eq!(run("(list (log 1 7) (log 8 2) (log 1))"), "(0 3.0 0)");
}

#[test]
fn asking_what_is_no_number_makes_no_message() {
    // A long string is not written out to be thrown away: that took a
    // millisecond and more each time.
    let started = std::time::Instant::now();
    assert_eq!(
        run("(define s (make-string 3000000 #\\a))
             (let loop ((n 0))
               (if (< n 20000) (begin (integer? s) (rational? s) (loop (+ n 1))) 'done))"),
        "done"
    );
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn what_is_written_for_a_program_is_all_of_it() {
    assert_eq!(
        run(
            "(list (length (read-from-string (write->string (iota 250001))))
                   (vector-length (read-from-string (write->string (make-vector 150000 7))))
                   (string-length (->string (iota 99999)))
                   (let ((port (open-output-string)))
                     (write (iota 120000) port)
                     (length (read-from-string (get-output-string port)))))"
        ),
        "(250001 150000 588885 120000)"
    );
    // Data that holds itself has no text, and says so; shared data that
    // does not hold itself is written each time it is met.
    for form in [
        "(define c (list 1 2)) (set-cdr! (cdr c) c) (write->string c)",
        "(define c (list 1 2)) (set-car! c c) (write->string c)",
        "(define v (vector 1 2)) (vector-set! v 0 v) (->string v)",
        "(define v (vector 1 2)) (vector-set! v 0 (list v)) (write v (open-output-string))",
    ] {
        let result = run(form);
        assert!(result.contains("the data holds itself"), "{form}: {result}");
    }
    assert_eq!(
        run("(define s (list 1 2)) (write->string (list s s (vector s s)))"),
        "\"((1 2) (1 2) #((1 2) (1 2)))\""
    );
    // For people the same data is shown with its rest left out.
    let shown = run("(define c (list 1 2)) (set-cdr! (cdr c) c) c");
    assert!(shown.ends_with("...)"), "{}", &shown[shown.len() - 20..]);
    let shown = run("(iota 99999)");
    assert!(
        shown.ends_with("99997 99998)"),
        "{}",
        &shown[shown.len() - 20..]
    );
}

#[test]
fn what_is_written_reads_back_also_with_a_comma_before_an_at() {
    assert_eq!(
        run("(define x (list 'unquote (string->symbol \"@a\")))
             (list (write->string x) (equal? x (read-from-string (write->string x)))
                   (write->string '(unquote a)) (write->string '(unquote-splicing a)))"),
        "(\"(unquote @a)\" #t \",a\" \",@a\")"
    );
}

#[test]
fn messages_show_the_start_of_a_long_value() {
    let result = run("(car (make-string 3000000 #\\a))");
    assert!(result.contains("car: expected a pair"), "{}", &result[..80]);
    assert!(result.len() < 500, "{}", result.len());
}

#[test]
fn the_parts_of_records_are_checked() {
    let record = "(define-record-type pt (mk x) pt? (x px set-px!)) (define p (mk 1))";
    for form in [
        "(%record-ref pt p 5 'px)",
        "(%record-set! pt p 5 2 'set-px!)",
        "(%record \"x\" 1)",
        "(%record pt 1 2 3)",
    ] {
        let result = run(&format!("{record} {form}"));
        assert!(result.starts_with("error:"), "{form}: {result}");
    }
    assert_eq!(run(&format!("{record} (set-px! p 4) (px p)")), "4");
}

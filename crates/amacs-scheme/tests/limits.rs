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

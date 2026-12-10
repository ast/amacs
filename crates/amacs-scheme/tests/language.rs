//! The language as programs see it.

mod common;
use common::{run, run_in};

use amacs_scheme::Vm;

#[test]
fn definitions_and_calls() {
    assert_eq!(run("(define x 2) (define (f a b) (+ a b x)) (f 1 2)"), "5");
    assert_eq!(run("(define (f . all) all) (f 1 2 3)"), "(1 2 3)");
    assert_eq!(
        run("(define (f a . more) (list a more)) (list (f 1) (f 1 2 3))"),
        "((1 ()) (1 (2 3)))"
    );
    assert_eq!(run("((lambda (a b) (- a b)) 5 3)"), "2");
    assert_eq!(run("(define ((adder n) m) (+ n m)) ((adder 2) 3)"), "5");
    assert_eq!(run("(define x 1) (set! x (+ x 1)) x"), "2");
    assert_eq!(
        run("(define (f) (define a 1) (define (g) (* a 2)) (g)) (f)"),
        "2"
    );
    assert_eq!(run("(apply + 1 2 '(3 4))"), "10");
    assert_eq!(run("(define x 5) (define (get) x) (define x 6) (get)"), "6");
}

#[test]
fn closures_share_what_they_capture() {
    assert_eq!(
        run("(define (counter)
               (let ((n 0))
                 (cons (lambda () (set! n (+ n 1)) n) (lambda () n))))
             (define c (counter))
             ((car c)) ((car c))
             (list ((cdr c)) ((cdr (counter))))"),
        "(2 0)"
    );
    // Each turn of a loop has its own variable.
    assert_eq!(
        run("(define procs (map (lambda (i) (lambda () i)) '(1 2 3)))
             (map (lambda (p) (p)) procs)"),
        "(1 2 3)"
    );
    assert_eq!(
        run("(define (f x) (lambda () (set! x (+ x 1)) x)) (define g (f 10)) (g) (g)"),
        "12"
    );
    assert_eq!(
        run("(define (even? n) (if (= n 0) #t (odd? (- n 1))))
             (define (odd? n) (if (= n 0) #f (even? (- n 1))))
             (define (f) (define (a n) (if (= n 0) 'a (b (- n 1)))) (define (b n) (if (= n 0) 'b (a (- n 1)))) (a 7))
             (list (even? 100) (f))"),
        "(#t b)"
    );
}

#[test]
fn tail_calls_do_not_grow_the_stack() {
    let looping = |body: &str| run(&format!("(define (loop n) {body}) (loop 300000)"));
    assert_eq!(looping("(if (= n 0) 'done (loop (- n 1)))"), "done");
    assert_eq!(
        looping("(cond ((= n 0) 'done) (else (loop (- n 1))))"),
        "done"
    );
    assert_eq!(
        looping("(and #t (or #f (if (= n 0) 'done (loop (- n 1)))))"),
        "done"
    );
    assert_eq!(
        looping("(when (> n -1) (if (= n 0) 'done (begin 1 (loop (- n 1)))))"),
        "done"
    );
    assert_eq!(
        looping("(let ((m (- n 1))) (if (< m 0) 'done (loop m)))"),
        "done"
    );
    assert_eq!(
        looping("(if (= n 0) 'done (apply loop (list (- n 1))))"),
        "done"
    );
    assert_eq!(
        looping("(case n ((0) 'done) (else (loop (- n 1))))"),
        "done"
    );
    assert_eq!(
        run("(do ((i 0 (+ i 1)) (sum 0 (+ sum i))) ((= i 300000) sum))"),
        "44999850000"
    );
    // Recursion that is not in tail position goes deep, and comes back.
    assert_eq!(
        run("(define (count n) (if (= n 0) 0 (+ 1 (count (- n 1))))) (count 100000)"),
        "100000"
    );
    assert_eq!(
        run("(define (forever n) (+ 1 (forever n))) (forever 1)"),
        "error: test.scm:1:26: too many calls are in progress at once; is a recursion missing its end?"
    );
}

#[test]
fn a_loop_that_calls_itself_starts_afresh() {
    // Each turn has variables of its own, for the closures made in it.
    assert_eq!(
        run("(let loop ((i 0) (made '()))
               (if (= i 3)
                   (map (lambda (f) (f)) made)
                   (loop (+ i 1) (cons (lambda () i) made))))"),
        "(2 1 0)"
    );
    assert_eq!(
        run("(let loop ((i 0) (made '()))
               (if (= i 3)
                   (map (lambda (f) (f)) made)
                   (let ((f (lambda () (set! i (+ i 10)) i)))
                     (loop (+ i 1) (cons f made)))))"),
        "(12 11 10)"
    );
    // A definition in the body has no value left over from the turn before.
    assert_eq!(
        run("(let loop ((i 0))
               (define a (if (= i 1) b 1))
               (define b 2)
               (if (= i 1) a (loop (+ i 1))))"),
        "error: test.scm:2:38: a variable is used before its definition has been reached"
    );
    // A definition inside a body is a loop too.
    assert_eq!(
        run("(define (sum n)
               (define (go i acc) (if (= i n) acc (go (+ i 1) (+ acc i))))
               (go 0 0))
             (sum 300000)"),
        "44999850000"
    );
    // The name may come to mean something else, by assignment or by a
    // binding nearer to the call.
    assert_eq!(
        run("(let loop ((i 0))
               (if (= i 0)
                   (begin (set! loop (lambda (i) 'other)) (loop 1))
                   'itself))"),
        "other"
    );
    assert_eq!(
        run("(let loop ((i 0)) (let ((loop (lambda (x) 'nearer))) (loop i)))"),
        "nearer"
    );
    // A call from a function inside the loop is an ordinary call.
    assert_eq!(
        run("(let loop ((i 0)) (if (= i 3) i ((lambda () (loop (+ i 1))))))"),
        "3"
    );
    assert_eq!(
        run("(let loop ((i 0)) (if (= i 0) (loop 1 2) i))"),
        "error: test.scm:1:31: loop: expected 1 argument, got 2"
    );
}

#[test]
fn loops_inside_expressions_and_each_other() {
    // A loop whose value something still waits for.
    assert_eq!(
        run("(define (f n) (+ 1000 (let loop ((i 0) (sum 0)) (if (= i n) sum (loop (+ i 1) (+ sum i))))))
             (list (f 4) (list 'a (do ((i 0 (+ i 1))) ((= i 3) i)) 'b))"),
        "(1006 (a 3 b))"
    );
    // One inside the other, the inner one using and leaving for the outer.
    assert_eq!(
        run("(define (pairs n)
               (let outer ((i 0) (found '()))
                 (if (= i n)
                     (reverse found)
                     (let inner ((j 0) (found found))
                       (cond ((= j n) (outer (+ i 1) found))
                             ((< i j) (inner (+ j 1) (cons (cons i j) found)))
                             (else (inner (+ j 1) found)))))))
             (pairs 3)"),
        "((0 . 1) (0 . 2) (1 . 2))"
    );
    assert_eq!(
        run("(define (table n)
               (do ((i 0 (+ i 1)) (rows '() (cons (do ((j 0 (+ j 1)) (row '() (cons (* i j) row)))
                                                      ((= j n) (reverse row)))
                                                  rows)))
                   ((= i n) (reverse rows))))
             (table 3)"),
        "((0 0 0) (0 1 2) (0 2 4))"
    );
    // The name used in other ways makes an ordinary procedure of the loop.
    assert_eq!(
        run("(let loop ((i 0)) (if (= i 3) '() (cons i (loop (+ i 1)))))"),
        "(0 1 2)"
    );
    assert_eq!(
        run("(let loop ((x '(1 (2 3) 4))) (if (pair? x) (apply + (map loop x)) x))"),
        "10"
    );
    assert_eq!(
        run("(let loop ((i 0)) (if (procedure? loop) (if (< i 2) (loop (+ i 1)) i) 'no))"),
        "2"
    );
    // The variables around a loop, assigned to in it and after it.
    assert_eq!(
        run("(define (f)
               (let ((count 0) (made '()))
                 (let loop ((i 0))
                   (when (< i 3)
                     (set! count (+ count i))
                     (set! made (cons (lambda () (* i count)) made))
                     (loop (+ i 1))))
                 (set! count 10)
                 (map (lambda (g) (g)) made)))
             (f)"),
        "(20 10 0)"
    );
    // An error in a loop says where.
    let report = run(
        "(define (f items)\n  (let loop ((rest items))\n    (if (null? rest) 'done (loop (cdr (car rest))))))\n(f '(1))",
    );
    assert!(report.starts_with("error: test.scm:3:"), "{report}");
    assert!(report.ends_with("cdr: expected a pair, got 1"), "{report}");
}

#[test]
fn built_in_procedures_with_instructions_of_their_own() {
    // The tests that are part of a conditional.
    assert_eq!(
        run("(map (lambda (x)
                    (list (if (null? x) 'null 'no)
                          (if (pair? x) 'pair 'no)
                          (if (not x) 'false 'no)
                          (if (eq? x 'a) 'a 'no)
                          (if (eqv? x 2) 'two 'no)))
                  (list '() '(1) #f 'a 2))"),
        "((null no no no no) (no pair no no no) (no no false no no) \
         (no no no a no) (no no no no two))"
    );
    assert_eq!(
        run("(define (order a b)
               (list (if (< a b) '< '-) (if (> a b) '> '-) (if (<= a b) '<= '-)
                     (if (>= a b) '>= '-) (if (= a b) '= '-)))
             (list (order 1 2) (order 2 2) (order 2.5 1.5) (order 1 1.5))"),
        "((< - <= - -) (- - <= >= =) (- > - >= -) (< - <= - -))"
    );
    // A number that is part of the instruction, with numbers of every kind.
    assert_eq!(
        run(
            "(define (both x) (list (+ x 1) (- x 1) (+ x -2) (- x 100000)))
             (list (both 5) (both 1.5))"
        ),
        "((6 4 3 -99995) (2.5 0.5 -0.5 -99998.5))"
    );
    assert_eq!(
        run(
            "(let ((most 9223372036854775807) (least -9223372036854775808))
               (list (equal? (+ most 1) (apply + (list most 1)))
                     (equal? (- least 1) (apply - (list least 1)))))"
        ),
        "(#t #t)"
    );
    assert_eq!(
        run("(define (f x) (if (< x 1) 'less 'more)) (f 'a)"),
        run("(define (f x) (if (apply < (list x 1)) 'less 'more)) (f 'a)")
    );
    assert_eq!(
        run("(define (f x) (+ x 1)) (f \"a\")"),
        run("(define (f x) (apply + (list x 1))) (f \"a\")")
    );

    // A name that is given another meaning has it in code compiled before
    // and after, and has its first meaning again when given it back.
    assert_eq!(
        run("(define (uses x)
               (list (+ x 1) (- x 1) (+ x x) (car (list x)) (if (< x 0) 'below 'not)
                     (if (null? x) 'null 'not) (if (not x) 'false 'true)))
             (define before (uses 5))
             (define first-meanings (list + - car < null? not))
             (define (+ a b) (list 'plus a b))
             (define (- a b) (list 'minus a b))
             (set! car (lambda (pair) 'car))
             (global-set! '< (lambda (a b) #t))
             (define (null? x) 'yes)
             (define (not x) #f)
             (define changed (uses 5))
             (define (uses-anew x) (list (+ x 1) (if (< x 0) 'below 'not)))
             (define anew (uses-anew 5))
             (set! + (list-ref first-meanings 0))
             (set! - (list-ref first-meanings 1))
             (set! car (list-ref first-meanings 2))
             (set! < (list-ref first-meanings 3))
             (set! null? (list-ref first-meanings 4))
             (set! not (list-ref first-meanings 5))
             (list before changed anew (uses 5))"),
        "((6 4 10 5 not not true) \
         ((plus 5 1) (minus 5 1) (plus 5 5) car below null true) \
         ((plus 5 1) below) \
         (6 4 10 5 not not true))"
    );
}

#[test]
fn special_forms() {
    assert_eq!(
        run("(list (if #f #f) (if '() 1 2) (when #f 1) (unless #f 1 2))"),
        "(#<void> 1 #<void> 2)"
    );
    assert_eq!(
        run("(list (and) (and 1 2) (and 1 #f 3) (or) (or #f 2) (or #f #f))"),
        "(#t 2 #f #f 2 #f)"
    );
    assert_eq!(
        run("(let* ((a 1) (b (+ a 1)) (a (* b 10))) (list a b))"),
        "(20 2)"
    );
    assert_eq!(run("(let ((a 1)) (let ((a 2) (b a)) (list a b)))"), "(2 1)");
    assert_eq!(
        run("(letrec ((f (lambda (n) (if (= n 0) 1 (* n (f (- n 1))))))) (f 10))"),
        "3628800"
    );
    assert_eq!(
        run("(define (kind x) (cond ((assv x '((1 . one))) => cdr) ((symbol? x) 'symbol) ((string? x)) (else 'other)))
             (map kind '(1 a \"s\" 2.5))"),
        "(one symbol #t other)"
    );
    assert_eq!(
        run("(define (kind x) (case x ((1 2 3) 'small) ((a b) 'letter) ((#\\x) => char-upcase) (else 'other)))
             (map kind '(2 b #\\x 99))"),
        "(small letter #\\X other)"
    );
    assert_eq!(
        run("(do ((i 0 (+ i 1)) (acc '() (cons i acc))) ((= i 3) acc))"),
        "(2 1 0)"
    );
    assert_eq!(
        run("(define-values (a b . c) (values 1 2 3 4)) (list a b c)"),
        "(1 2 (3 4))"
    );
    assert_eq!(
        run("(define (f) (define-values (a b) (values 1 2)) (+ a b)) (f)"),
        "3"
    );
    assert_eq!(
        run("(let*-values (((a b) (values 1 2)) ((c) (values (+ a b)))) c)"),
        "3"
    );
    assert_eq!(
        run("(receive-like)"),
        "error: test.scm:1:2: unbound variable: receive-like"
    );
    assert_eq!(run("(let loop ((i 0)) (if (< i 3) (loop (+ i 1)) i))"), "3");
    assert_eq!(run("(define i 0) (while (< i 5) (set! i (+ i 1))) i"), "5");
}

#[test]
fn quasiquote() {
    assert_eq!(run("(let ((x 1) (y '(2 3))) `(a ,x ,@y b))"), "(a 1 2 3 b)");
    assert_eq!(run("`#(1 ,(+ 1 1))"), "#(1 2)");
    assert_eq!(run("`(1 `(2 ,(3 ,(+ 1 3))))"), "(1 `(2 ,(3 4)))");
    assert_eq!(run("(let ((f (lambda (x) (* x 2)))) ((car `(,f)) 4))"), "8");
    assert_eq!(run("`(1 . ,(+ 1 1))"), "(1 . 2)");
    assert_eq!(run("'(a . (b . (c)))"), "(a b c)");
    assert_eq!(run("(quote #:key)"), "#:key");
}

#[test]
fn macros_keep_their_names_apart() {
    // The macro's `tmp` is not the user's `tmp`.
    assert_eq!(
        run("(define-syntax swap! (syntax-rules () ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))
             (let ((tmp 1) (other 2)) (swap! tmp other) (list tmp other))"),
        "(2 1)"
    );
    // The macro's `if` is the real one though the user has a variable `if`.
    assert_eq!(
        run("(define-syntax my-or (syntax-rules () ((_) #f) ((_ e) e) ((_ e r ...) (let ((t e)) (if t t (my-or r ...))))))
             (let ((t 5) (if list)) (my-or #f t))"),
        "5"
    );
    // A name the macro refers to means what it meant where the macro is.
    assert_eq!(
        run("(define (helper x) (* x 2))
             (define-syntax twice (syntax-rules () ((_ e) (helper e))))
             (let ((helper (lambda (x) 'wrong))) (twice 4))"),
        "8"
    );
    assert_eq!(
        run("(define-syntax for (syntax-rules (in) ((_ x in items body ...) (for-each (lambda (x) body ...) items))))
             (define total 0) (for x in '(1 2 3) (set! total (+ total x))) total"),
        "6"
    );
    assert_eq!(
        run("(define-syntax my-let (syntax-rules () ((_ ((name value) ...) body ...) ((lambda (name ...) body ...) value ...))))
             (my-let ((a 1) (b 2)) (+ a b))"),
        "3"
    );
    assert_eq!(
        run(
            "(define-syntax flat (syntax-rules () ((_ (a ...) ...) '(a ... ...))))
             (flat (1 2) (3) ())"
        ),
        "(1 2 3)"
    );
    assert_eq!(
        run("(define (f) (define-syntax ten (syntax-rules () ((_) 10))) (+ (ten) 1)) (f)"),
        "11"
    );
    assert_eq!(
        run(
            "(define-syntax-rule (unless2 test body ...) (if test #f (begin body ...))) (unless2 #f 1 2)"
        ),
        "2"
    );
    assert_eq!(
        run("(define-syntax m (syntax-rules () ((_ a) a))) (m 1 2)"),
        "error: test.scm:1:47: no rule of the macro matches this use"
    );
    assert_eq!(
        run("(define-syntax forever (syntax-rules () ((_) (forever)))) (forever)"),
        "error: test.scm:1:59: this macro's expansion does not come to an end"
    );
}

#[test]
fn errors_say_what_and_where() {
    assert_eq!(run("(foo)"), "error: test.scm:1:2: unbound variable: foo");
    assert_eq!(
        run("\n  (car '())"),
        "error: test.scm:2:3: car: expected a pair, got ()"
    );
    assert_eq!(
        run("(define (f x) x) (f 1 2)"),
        "error: test.scm:1:18: f: expected 1 argument, got 2"
    );
    assert_eq!(
        run("((lambda (a b . c) a) 1)"),
        "error: test.scm:1:1: a procedure: expected at least 2 arguments, got 1"
    );
    assert_eq!(
        run("(5 5)"),
        "error: test.scm:1:1: this is not a procedure and cannot be called: 5"
    );
    assert_eq!(
        run("(error \"no such thing:\" 'x \"y\" 3)"),
        "error: test.scm:1:1: no such thing: x \"y\" 3"
    );
    assert_eq!(
        run("(raise 'oops)"),
        "error: test.scm:1:1: uncaught exception: oops"
    );
    assert_eq!(
        run("(if)"),
        "error: test.scm:1:1: if takes a test, a consequence and at most one alternative"
    );
    assert_eq!(
        run("(let ((x)) x)"),
        "error: test.scm:1:7: a binding is a name and a value"
    );
    assert_eq!(
        run("(lambda (1) 1)"),
        "error: test.scm:1:10: a parameter must be an identifier"
    );
    assert_eq!(
        run("(define (f) (define x 1))"),
        "error: test.scm:1:1: a body must end with an expression, not a definition"
    );
    assert_eq!(
        run("(+ 1 (if #t (define x 1)))"),
        "error: test.scm:1:13: a definition is only allowed at the top level or at the start of a body"
    );
    assert_eq!(
        run("(1 2"),
        "error: test.scm:1:1: this bracket is never closed"
    );
    assert_eq!(
        run("(set! nowhere 1)"),
        "error: test.scm:1:1: set!: there is no variable nowhere"
    );
    assert_eq!(
        run("(define (f) (g)) (define (g) y) (define y 1) (f) (letrec ((a b) (b 1)) a)"),
        "error: test.scm:1:62: a variable is used before its definition has been reached"
    );
    assert_eq!(run("else"), "error: test.scm:1:1: unbound variable: else");
    assert_eq!(
        run("(vector-ref (vector 1 2) 2)"),
        "error: test.scm:1:1: vector-ref: there is no item number 2"
    );
    assert_eq!(
        run("(+ 'a 1)"),
        "error: test.scm:1:1: +: expected a number, got a"
    );
    assert_eq!(
        run("(quotient 1 0)"),
        "error: test.scm:1:1: quotient: division by zero"
    );
}

#[test]
fn errors_carry_the_calls_that_led_to_them() {
    let mut vm = Vm::new();
    let report = vm
        .eval(
            "(define (inner x)\n  (+ 1 (car x)))\n(define (middle x)\n  (list (inner x)))\n(define (outer)\n  (vector (middle 5)))\n(outer)",
            "trace.scm",
        )
        .unwrap_err();
    assert_eq!(
        report.to_string(),
        "error: car: expected a pair, got 5\n  at trace.scm:2:8\n  in inner, at trace.scm:2:8\n  in middle, at trace.scm:4:9\n  in outer, at trace.scm:6:11\n  in top level, at trace.scm:7:1"
    );
    // The same is there for the program to look at.
    assert_eq!(
        run_in(&mut vm, "(guard (e (#t (error-object-trace e))) (outer))"),
        "((inner . \"trace.scm:2:8\") (middle . \"trace.scm:4:9\") (outer . \"trace.scm:6:11\") (#f . \"test.scm:1:1\"))"
    );
}

#[test]
fn guard_and_handlers() {
    assert_eq!(
        run("(guard (e ((symbol? e) (list 'sym e)) ((string? e) 'str)) (raise 'boom))"),
        "(sym boom)"
    );
    assert_eq!(
        run("(guard (e ((string? e) 'str)) (guard (e2 ((number? e2) 'num)) (raise \"s\")))"),
        "str"
    );
    assert_eq!(
        run("(guard (e (#f 'no)) (raise 'unhandled))"),
        "error: test.scm:1:1: uncaught exception: unhandled"
    );
    assert_eq!(
        run(
            "(guard (e ((error-object? e) (list (error-object-message e) (error-object-irritants e)))) (error \"bad\" 1 '(2)))"
        ),
        "(\"bad\" (1 (2)))"
    );
    assert_eq!(
        run("(guard (e (#t (error-object->string e))) (vector-ref (vector) 0))"),
        "\"vector-ref: there is no item number 0\""
    );
    assert_eq!(
        run("(guard (e ((assq 'a e) => cdr) ((assq 'b e))) (raise (list (cons 'a 42))))"),
        "42"
    );
    assert_eq!(run("(+ 1 (guard (e (#t 10)) (+ 100 (raise 'x))))"), "11");
    assert_eq!(
        run("(guard (e (#t (list 'outer e))) (guard (e (#t (raise (list 'again e)))) (raise 1)))"),
        "(outer (again 1))"
    );
    // A handler is called where the error is, and can give a value back.
    assert_eq!(
        run("(with-exception-handler (lambda (e) 42) (lambda () (+ 1 (raise-continuable 'c))))"),
        "43"
    );
    // Returning from one for an error that cannot be continued passes it on.
    assert_eq!(
        run("(define log '())
             (guard (e (#t (list e log)))
               (with-exception-handler (lambda (e) (set! log (cons 'seen log)) 'ignored)
                 (lambda () (+ 1 (raise 'fatal)))))"),
        "(fatal (seen))"
    );
    // While a handler runs, the handlers outside it are in force.
    assert_eq!(
        run("(with-exception-handler (lambda (e) (list 'outer e))
               (lambda () (with-exception-handler (lambda (e) (raise-continuable (list 'inner e)))
                            (lambda () (raise-continuable 1)))))"),
        "(outer (inner 1))"
    );
    assert_eq!(
        run("(define trail '())
             (define (note x) (set! trail (cons x trail)))
             (guard (e (#t (note 'caught)))
               (dynamic-wind (lambda () (note 'in)) (lambda () (error \"x\")) (lambda () (note 'out))))
             (reverse trail)"),
        "(in out caught)"
    );
    assert_eq!(run("(unwind-protect 1 2 3)"), "1");
}

#[test]
fn escapes() {
    assert_eq!(run("(+ 1 (call/cc (lambda (k) (+ 10 (k 1)))))"), "2");
    assert_eq!(
        run(
            "(call-with-current-continuation (lambda (k) (for-each (lambda (x) (when (negative? x) (k x))) '(1 -2 3)) 'none))"
        ),
        "-2"
    );
    // An escape passes through guards and handlers that are for errors.
    assert_eq!(
        run(
            "(call/cc (lambda (k) (guard (e (#t 'guarded)) (with-exception-handler (lambda (e) 'handled) (lambda () (k 'escaped))))))"
        ),
        "escaped"
    );
    assert_eq!(
        run("(define trail '())
             (call/cc (lambda (k) (dynamic-wind (lambda () #f) (lambda () (k 1)) (lambda () (set! trail 'unwound)))))
             trail"),
        "unwound"
    );
    assert_eq!(
        run("(call-with-values (lambda () (call/cc (lambda (k) (k 1 2)))) list)"),
        "(1 2)"
    );
    assert_eq!(
        run("(define saved #f) (call/cc (lambda (k) (set! saved k))) (saved 1)"),
        "error: test.scm:1:57: an escape procedure was called after the call that made it had returned"
    );
}

#[test]
fn coroutines() {
    assert_eq!(
        run("(define (generator items)
               (make-coroutine (lambda () (for-each yield items) 'end)))
             (define g (generator '(a b)))
             (list (coroutine-state g) (coroutine-resume g) (coroutine-state g)
                   (coroutine-resume g) (coroutine-resume g) (coroutine-state g))"),
        "(new a suspended b end done)"
    );
    // What a coroutine is resumed with is what its yield returns.
    assert_eq!(
        run("(define c (make-coroutine (lambda () (let loop ((sum 0)) (loop (+ sum (yield sum)))))))
             (coroutine-resume c)
             (list (coroutine-resume c 5) (coroutine-resume c 10))"),
        "(5 15)"
    );
    // An error in a coroutine comes out where it was resumed.
    assert_eq!(
        run("(define c (make-coroutine (lambda () (car 1))))
             (list (guard (e (#t 'caught)) (coroutine-resume c)) (coroutine-state c))"),
        "(caught done)"
    );
    assert_eq!(
        run("(define c (make-coroutine (lambda () 1))) (coroutine-resume c) (coroutine-resume c)"),
        "error: test.scm:1:64: coroutine-resume: expected a coroutine that is waiting #<coroutine>"
    );
    assert_eq!(
        run("(yield 1)"),
        "error: test.scm:1:1: yield: no coroutine is running"
    );
    // Coroutines in coroutines.
    assert_eq!(
        run("(define inner (make-coroutine (lambda () (yield 1) (yield 2) 'inner-done)))
             (define outer (make-coroutine (lambda () (yield (coroutine-resume inner)) (yield (coroutine-resume inner)) 'outer-done)))
             (list (coroutine-resume outer) (coroutine-resume outer) (coroutine-resume outer))"),
        "(1 2 outer-done)"
    );
}

#[test]
fn numbers() {
    assert_eq!(
        run("(list (+) (*) (+ 1 2.5) (- 5) (/ 6 3) (/ 1 2) (/ 2.0) (* 1.5 2))"),
        "(0 1 3.5 -5 2 1/2 0.5 3.0)"
    );
    assert_eq!(
        run(
            "(list (quotient 7 2) (remainder -7 2) (modulo -7 2) (modulo 7 -2) (expt 2 10) (expt 2 0.5) (expt 2 -1))"
        ),
        "(3 -1 1 -1 1024 1.4142135623730951 1/2)"
    );
    assert_eq!(
        run(
            "(list (max 1 2.0) (min 1 2) (abs -5) (gcd 12 18) (lcm 4 6) (sqrt 16) (sqrt 2) (exact 2.0) (inexact 1))"
        ),
        "(2.0 1 5 6 12 4 1.4142135623730951 2 1.0)"
    );
    assert_eq!(
        run("(list (floor 2.5) (ceiling 2.5) (round 2.5) (round 3.5) (truncate -2.5) (round 7))"),
        "(2.0 3.0 2.0 4.0 -2.0 7)"
    );
    assert_eq!(
        run("(list (= 1 1.0) (< 1 2 3) (< 1 3 2) (>= 2 2 1) (eqv? 1 1.0) (equal? 2 2))"),
        "(#t #t #f #t #f #t)"
    );
    // Integers that outgrow 64 bits go on exactly, and come back when
    // they fit again.
    assert_eq!(
        run(
            "(list (* 4611686018427387904 2) (+ 9223372036854775807 1) (- -9223372036854775807 2)
                   (- (expt 2 64) (expt 2 64) -1) (exact-integer? (expt 3 100)) (expt 2 100))"
        ),
        "(9223372036854775808 9223372036854775808 -9223372036854775809 1 #t 1267650600228229401496703205376)"
    );
    // Fractions are exact, in lowest terms, and become integers when they
    // are whole.
    assert_eq!(
        run(
            "(list (+ 1/3 1/6) (* 2/3 3/2) (/ 6 4) (exact .25) (inexact 1/3) (numerator 6/4) (denominator 6/4)
                   (floor -7/2) (round 5/2) (round 7/2) (< 1/3 0.34) (= 1/2 0.5) (max 1/2 0.25))"
        ),
        "(1/2 1 3/2 1/4 0.3333333333333333 3 2 -4 2 4 #t #t 0.5)"
    );
    // Equal numbers are eqv? and the same key, also when each is an object.
    assert_eq!(
        run(
            "(define t (make-hash-table))
             (hash-table-set! t (expt 2 70) 'big)
             (hash-table-set! t 1/3 'third)
             (list (eqv? (expt 2 70) (expt 2 70)) (equal? 1/3 (/ 2 6)) (memv (expt 2 70) (list 1 (expt 2 70)))
                   (hash-table-ref t (* (expt 2 35) (expt 2 35))) (hash-table-ref t (/ 1 3)))"
        ),
        "(#t #t (1180591620717411303424) big third)"
    );
    assert_eq!(
        run(
            "(list (exact-integer-sqrt (expt 10 40)) (sqrt 1/4) (rationalize (exact .3) 1/10) (string->number \"#e1.2\"))"
        ),
        "(100000000000000000000 0 1/2 1/3 6/5)"
    );
    assert_eq!(
        run(
            "(list (number->string 255 16) (number->string -5 2) (string->number \"ff\" 16) (string->number \"1e3\") (string->number \"x\"))"
        ),
        "(\"ff\" \"-101\" 255 1000.0 #f)"
    );
    assert_eq!(
        run("(list (exact->inexact 1/4) #xff #b101 1e2 -0.5 +inf.0 (- +inf.0) (nan? +nan.0))"),
        "(0.25 255 5 100.0 -0.5 +inf.0 -inf.0 #t)"
    );
    assert_eq!(
        run(
            "(list (integer? 2.0) (integer? 2.5) (exact? 2.0) (number? 'a) (zero? 0.0) (even? 10) (odd? 10))"
        ),
        "(#t #f #f #f #t #t #f)"
    );
    assert_eq!(
        run("(call-with-values (lambda () (floor/ -7 2)) list)"),
        "(-4 1)"
    );
    assert_eq!(run("(let ((r (random 10))) (and (>= r 0) (< r 10)))"), "#t");
}

#[test]
fn lists() {
    assert_eq!(
        run(
            "(list (length '(1 2 3)) (append '(1) '(2) '() '(3 4)) (append) (append '(1) 2) (reverse '(1 2 3)))"
        ),
        "(3 (1 2 3 4) () (1 . 2) (3 2 1))"
    );
    assert_eq!(
        run(
            "(list (list-tail '(1 2 3) 1) (list-ref '(1 2 3) 2) (memq 'c '(a b c d)) (member \"b\" '(\"a\" \"b\")) (assq 'b '((a 1) (b 2))) (assoc 2.0 '((1 a) (2 b)) =))"
        ),
        "((2 3) 3 (c d) (\"b\") (b 2) (2 b))"
    );
    assert_eq!(
        run(
            "(list (cadr '(1 2 3)) (cddr '(1 2 3)) (caar '((1) 2)) (first '(1 2)) (last '(1 2 3)) (list? '(1 . 2)) (pair? '()) (null? '()))"
        ),
        "(2 (3) 1 1 3 #f #f #t)"
    );
    assert_eq!(
        run(
            "(list (filter odd? '(1 2 3 4 5)) (remove odd? '(1 2 3)) (fold + 0 '(1 2 3)) (fold cons '() '(1 2 3)) (fold-right cons '() '(1 2 3)) (reduce max 0 '(3 9 2)))"
        ),
        "((1 3 5) (2) 6 (3 2 1) (1 2 3) 9)"
    );
    assert_eq!(
        run(
            "(list (find even? '(1 2 3)) (find even? '(1 3)) (any even? '(1 2)) (every even? '(2 4)) (every even? '()) (count even? '(1 2 4)) (list-index even? '(1 3 4)))"
        ),
        "(2 #f #t #t #t 2 2)"
    );
    assert_eq!(
        run(
            "(list (iota 3) (iota 3 1) (make-list 2 'x) (delete 2 '(1 2 3 2)) (delete-duplicates '(1 2 1 3 2)) (append-map list '(1 2)) (filter-map (lambda (x) (and (odd? x) (* x x))) '(1 2 3)))"
        ),
        "((0 1 2) (1 2 3) (x x) (1 3) (1 2 3) (1 2) (1 9))"
    );
    assert_eq!(
        run(
            "(list (sort '(3 1 2) <) (sort '(\"b\" \"a\") string<?) (sort (vector 2 1) <) (list-sort > '(1 3 2)))"
        ),
        "((1 2 3) (\"a\" \"b\") #(1 2) (3 2 1))"
    );
    // Sorting keeps the order of items that compare the same.
    assert_eq!(
        run("(sort '((1 . a) (0 . b) (1 . c) (0 . d)) (lambda (x y) (< (car x) (car y))))"),
        "((0 . b) (0 . d) (1 . a) (1 . c))"
    );
    assert_eq!(
        run("(let ((l (list 1 2 3))) (set-car! (cdr l) 'x) (list-set! l 2 'y) l)"),
        "(1 x y)"
    );
    assert_eq!(
        run("(map (lambda (x y z) (+ x y z)) '(1 2) '(10 20) '(100 200 300))"),
        "(111 222)"
    );
    assert_eq!(
        run("(let ((n 0)) (for-each (lambda (a b) (set! n (+ n (* a b)))) '(1 2) '(3 4)) n)"),
        "11"
    );
    assert_eq!(run("(length (map (lambda (x) x) (iota 200000)))"), "200000");
}

#[test]
fn lists_that_do_not_end() {
    assert_eq!(
        run("(list (length '()) (length '(1 2 3)) (reverse '()) (reverse '(1 2 3)))"),
        "(0 3 () (3 2 1))"
    );
    assert_eq!(
        run("(list (list? '(1 2)) (list? '(1 . 2)) (list? 5))"),
        "(#t #f #f)"
    );
    assert_eq!(
        run("(length '(1 2 . 3))"),
        "error: test.scm:1:1: length: expected a list, got (1 2 . 3)"
    );
    assert_eq!(
        run("(reverse '(1 2 . 3))"),
        "error: test.scm:1:1: reverse: expected a list, got (1 2 . 3)"
    );
    let circle = "(define circle (list 1 2 3)) (set-cdr! (cddr circle) circle)";
    assert_eq!(run(&format!("{circle} (list? circle)")), "#f");
    assert!(run(&format!("{circle} (length circle)")).contains("length: expected a list"));
    assert!(run(&format!("{circle} (reverse circle)")).contains("reverse: expected a list"));
}

#[test]
fn strings_and_chars() {
    assert_eq!(
        run(
            "(list (string-length \"åäö\") (string-ref \"åäö\" 1) (substring \"hello\" 1 3) (string-append \"a\" \"b\" \"c\") (string-upcase \"abc\"))"
        ),
        "(3 #\\ä \"el\" \"abc\" \"ABC\")"
    );
    assert_eq!(
        run(
            "(list (string=? \"a\" \"a\" \"a\") (string<? \"a\" \"b\") (string-ci=? \"Ab\" \"aB\") (string-prefix? \"he\" \"hello\") (string-suffix? \"lo\" \"hello\") (string-contains? \"hello\" \"ell\") (string-search \"hello\" \"l\") (string-search \"hello\" \"z\"))"
        ),
        "(#t #t #t #t #t #t 2 #f)"
    );
    assert_eq!(
        run(
            "(list (string-join '(\"a\" \"b\") \", \") (string-split \"a,b,,c\" #\\,) (string-split \"  two  words \") (string-trim \"  x \") (string-replace \"a-b-c\" \"-\" \"+\"))"
        ),
        "(\"a, b\" (\"a\" \"b\" \"\" \"c\") (\"two\" \"words\") \"x\" \"a+b+c\")"
    );
    assert_eq!(
        run(
            "(list (string->list \"abc\") (list->string '(#\\a #\\b)) (string->symbol \"x y\") (symbol->string 'abc) (string #\\a \"b\" 1) (string-pad-left \"5\" 3 #\\0) (string-pad-right \"abcd\" 2))"
        ),
        "((#\\a #\\b #\\c) \"ab\" |x y| \"abc\" \"ab1\" \"005\" \"ab\")"
    );
    assert_eq!(
        run(
            "(list (char-upcase #\\a) (char->integer #\\A) (integer->char 955) (char<? #\\a #\\b #\\c) (char-numeric? #\\5) (char-whitespace? #\\space) (digit-value #\\7))"
        ),
        "(#\\A 65 #\\λ #t #t #t 7)"
    );
    assert_eq!(
        run(
            "(list (string-map char-upcase \"abc\") (string-copy \"hello\" 2) (string-null? \"\") (write->string \"a\\nb\") (->string '(1 \"two\" #\\3)))"
        ),
        "(\"ABC\" \"llo\" #t \"\\\"a\\\\nb\\\"\" \"(1 two 3)\")"
    );
    assert_eq!(
        run("(string-ref \"abc\" 3)"),
        "error: test.scm:1:1: string-ref: there is no char number 3"
    );
    assert_eq!(
        run("(substring \"abc\" 2 1)"),
        "error: test.scm:1:1: substring: the range 2 to 1 is not within the 3 items there are"
    );
}

#[test]
fn vectors_tables_records() {
    assert_eq!(
        run(
            "(let ((v (make-vector 3 0))) (vector-set! v 0 'a) (list v (vector-length v) (vector->list v 1) (vector-map + #(1 2) #(10 20)) (vector-append #(1) #(2 3)) (vector-copy #(1 2 3) 1)))"
        ),
        "(#(a 0 0) 3 (0 0) #(11 22) #(1 2 3) #(2 3))"
    );
    assert_eq!(
        run("(define t (make-hash-table))
             (hash-table-set! t 'a 1) (hash-table-set! t \"key\" 2) (hash-table-set! t 3 'three) (hash-table-set! t 'a 10)
             (hash-table-update!/default t 'n (lambda (n) (+ n 1)) 0)
             (hash-table-delete! t 3)
             (list (hash-table-ref t 'a) (hash-table-ref t \"key\") (hash-table-ref t 'none) (hash-table-ref t 'none 'default)
                   (hash-table-count t) (hash-table-keys t) (hash-table->alist t) (hash-table-contains? t 3))"),
        "(10 2 #f default 3 (a \"key\" n) ((a . 10) (\"key\" . 2) (n . 1)) #f)"
    );
    assert_eq!(
        run("(define-record-type <point> (make-point x y) point? (x point-x set-point-x!) (y point-y))
             (define p (make-point 1 2))
             (set-point-x! p 10)
             (list (point? p) (point? 5) (point-x p) (point-y p) p (record->list p) (record? p))"),
        "(#t #f 10 2 #<point 10 2> (<point> (x . 10) (y . 2)) #t)"
    );
    assert_eq!(
        run(
            "(define-record-type a (make-a v) a? (v a-v)) (define-record-type b (make-b v) b? (v b-v)) (a-v (make-b 1))"
        ),
        "error: test.scm:1:1: a-v: expected a a, got #<b 1>"
    );
    assert_eq!(
        run(
            "(list (equal? '(1 #(2 \"x\")) '(1 #(2 \"x\"))) (eq? '() '()) (equal? \"a\" \"b\") (eqv? \"a\" \"a\") (eq? 'a 'a))"
        ),
        "(#t #t #f #f #t)"
    );
}

#[test]
fn parameters_and_promises() {
    assert_eq!(
        run("(define p (make-parameter 10 (lambda (x) (* x 2))))
             (define (get) (p))
             (list (get) (parameterize ((p 3)) (get)) (guard (e (#t (get))) (parameterize ((p 4)) (error \"x\"))) (get))"),
        "(20 6 20 20)"
    );
    assert_eq!(
        run(
            "(define n 0) (define p (delay (begin (set! n (+ n 1)) n))) (list (force p) (force p) (force 5) (force (make-promise 6)))"
        ),
        "(1 1 5 6)"
    );
    assert_eq!(
        run(
            "(define (stream-from n) (cons n (delay (stream-from (+ n 1)))))
             (define (take s k) (if (= k 0) '() (cons (car s) (take (force (cdr s)) (- k 1)))))
             (take (stream-from 5) 3)"
        ),
        "(5 6 7)"
    );
    // A long chain of delay-force does not grow the stack.
    assert_eq!(
        run(
            "(define (loop n) (if (= n 0) (delay 'done) (delay-force (loop (- n 1))))) (force (loop 100000))"
        ),
        "done"
    );
}

#[test]
fn output_is_collected() {
    let mut vm = Vm::new();
    run_in(
        &mut vm,
        "(display \"a\") (write \"b\") (newline) (display '(1 #\\c \"s\")) (write-string \"!\")",
    );
    assert_eq!(vm.core.output, "a\"b\"\n(1 c s)!");
    assert_eq!(
        run_in(
            &mut vm,
            "(with-output-to-string (lambda () (display 'inner) (write 1.5)))"
        ),
        "\"inner1.5\""
    );
    assert_eq!(vm.core.output, "a\"b\"\n(1 c s)!");
}

#[test]
fn eval_runs_data_as_code() {
    assert_eq!(run("(eval '(+ 1 2))"), "3");
    assert_eq!(run("(eval (list 'define 'made-up 5)) made-up"), "5");
    assert_eq!(
        run("(eval (read-from-string \"(map (lambda (x) (* x x)) '(1 2 3))\"))"),
        "(1 4 9)"
    );
    assert_eq!(run("(read-from-string \"\")"), "#<eof>");
    assert_eq!(
        run(
            "(eval-string \"(define-syntax twice (syntax-rules () ((_ e) (* 2 e)))) (define (f x) (twice x)) (f 4)\")"
        ),
        "8"
    );
    assert_eq!(run("(eval-string \"\")"), "#<void>");
    assert_eq!(
        run("(eval-string \"(define ok 1)\\n(car ok)\" \"lib.scm\")"),
        "error: lib.scm:2:1: car: expected a pair, got 1"
    );
    assert_eq!(
        run("(eval-string \"(define (g) 1\" \"lib.scm\")"),
        "error: lib.scm:1:1: this bracket is never closed"
    );
    assert_eq!(
        run("(guard (e (#t (error-object-message e))) (read-from-string \"(1\"))"),
        "\"read-from-string: this bracket is never closed, at line 1, column 1 of the string\""
    );
}

#[test]
fn deep_nesting_is_handled() {
    // Code nested as deep as anyone writes it, and deeper.
    let depth = 900;
    let nested = format!("{}1{}", "(list ".repeat(depth), ")".repeat(depth));
    let source =
        format!("(define (depth x) (if (pair? x) (+ 1 (depth (car x))) 0)) (depth {nested})");
    assert_eq!(run(&source), depth.to_string());
    let too_deep = format!("{}1{}", "(".repeat(50_000), ")".repeat(50_000));
    assert_eq!(
        run(&too_deep),
        "error: test.scm:1:1001: brackets are nested too deeply"
    );
    let by_macro =
        "(define-syntax nest (syntax-rules () ((_) 0) ((_ x more ...) (+ 1 (nest more ...)))))";
    let many = "x ".repeat(5000);
    assert_eq!(
        run(&format!("{by_macro} (nest {many})")),
        "error: test.scm:1:87: this code is nested too deeply"
    );
    // Data has no limit: it is built, compared and written without one.
    let build =
        "(define (nest n) (let loop ((n n) (x '())) (if (= n 0) x (loop (- n 1) (list x)))))";
    assert_eq!(
        run(&format!("{build} (equal? (nest 200000) (nest 200000))")),
        "#t"
    );
    assert_eq!(
        run(&format!(
            "{build} (string-length (write->string (nest 30000)))"
        )),
        "60002"
    );
    assert_eq!(
        run(&format!("{build} (eval (list 'quote (nest 200000)))")),
        "error: test.scm:1:85: eval: this code is nested too deeply"
    );
}

#[test]
fn lists_turned_around_in_place() {
    assert_eq!(
        run("(list (reverse! '()) (reverse! (list 1)) (reverse! (list 1 2 3)))"),
        "(() (1) (3 2 1))"
    );
    assert_eq!(
        run(
            "(list (append-reverse! (list 3 2 1) '(4 5)) (append-reverse! '() '(1)) (append-reverse! (list 1) 2))"
        ),
        "((1 2 3 4 5) (1) (1 . 2))"
    );
    // The result is made of the pairs of the list.
    assert_eq!(
        run(
            "(define items (list 1 2 3)) (define turned (reverse! items)) (list (eq? items (cddr turned)) items)"
        ),
        "(#t (1))"
    );
    // What sort and its like are given is left as it was.
    assert_eq!(
        run("(define items (list 3 1 2 5 4))
             (list (sort items <) (map - items) (filter odd? items) (delete-duplicates items) items)"),
        "((1 2 3 4 5) (-3 -1 -2 -5 -4) (3 1 5) (3 1 2 5 4) (3 1 2 5 4))"
    );
    assert_eq!(
        run("(call-with-values (lambda () (partition even? '(1 2 3 4 5))) list)"),
        "((2 4) (1 3 5))"
    );
}

#[test]
fn strings_as_keys_of_a_hash_table() {
    assert_eq!(
        run("(define t (make-hash-table))
             (define name (string-append \"a\" \"b\"))
             (hash-table-set! t name 1)
             (hash-table-set! t \"ab\" 2)
             (hash-table-set! t 'ab 3)
             (hash-table-set! t \"c\" 4)
             (define before (list (hash-table-count t) (hash-table-ref t (string #\\a #\\b))
                                  (hash-table-ref t 'ab) (hash-table-contains? t \"c\")))
             (hash-table-delete! t (string-append \"a\" \"b\"))
             (hash-table-delete! t \"not there\")
             (list before (hash-table-keys t) (hash-table-ref t \"ab\" 'none))"),
        "((3 2 3 #t) (ab \"c\") none)"
    );
}

#[test]
fn optional_and_keyword_parameters() {
    let define = "(define (box text #:optional (pad 1) fill #:key (width (+ pad 10)) height)
                    \"A box.\"
                    (list text pad fill width height))";
    let call = |args: &str| run(&format!("{define} (box {args})"));
    assert_eq!(call("\"a\""), "(\"a\" 1 #f 11 #f)");
    // Optional ones by place; a default can use the parameters before it.
    assert_eq!(call("\"a\" 3 #\\x"), "(\"a\" 3 #\\x 13 #f)");
    // Keywords after them, in any order, and the optional ones stop at
    // the first keyword.
    assert_eq!(call("\"a\" #:height 2 #:width 5"), "(\"a\" 1 #f 5 2)");
    assert_eq!(call("\"a\" 4 #:width 5"), "(\"a\" 4 #f 5 #f)");
    // What is wrong is said with the procedure's name and its keywords.
    // The error is placed at the parameters, and the trace has the call.
    let error = call("\"a\" #:wdth 5");
    assert!(
        error.ends_with("box: there is no keyword #:wdth; it takes #:width, #:height"),
        "{error}"
    );
    let error = call("\"a\" #:width");
    assert!(
        error.ends_with("box: #:width needs a value after it"),
        "{error}"
    );
    let error = call("\"a\" 1 2 3");
    assert!(
        error.ends_with("box: expected a keyword (#:width, #:height), got 3"),
        "{error}"
    );
    assert!(call("").starts_with("error: "), "the text is required");

    // The parameters show as they were written; the documentation stays
    // the procedure's.
    assert_eq!(
        run(&format!("{define} (procedure-parameters box)")),
        "(text #:optional pad fill #:key width height)"
    );
    assert_eq!(
        run(&format!("{define} (procedure-documentation box)")),
        "\"A box.\""
    );
    // One required, two optional, and two keywords with a value each.
    assert_eq!(run(&format!("{define} (procedure-arity box)")), "(1 . 7)");
    check(&[
        ("(procedure-arity (lambda (a #:optional b) b))", "(1 . 2)"),
        (
            "(procedure-arity (lambda (#:key x #:rest more) x))",
            "(0 . #f)",
        ),
        ("(procedure-arity (lambda (a . more) a))", "(1 . #f)"),
        ("(procedure-arity (lambda (a b) a))", "(2 . 2)"),
    ]);

    // Optional ones alone, a rest after keywords, and lambda.
    assert_eq!(
        run("(define (f a #:optional b) (list a b)) (list (f 1) (f 1 2))"),
        "((1 #f) (1 2))"
    );
    let error = run("(define (f a #:optional b) b) (f 1 2 3)");
    assert!(
        error.ends_with("f: too many arguments, 1 more than it takes"),
        "{error}"
    );
    assert_eq!(
        run("((lambda (#:key (x 1) #:rest more) (list x more)) #:x 2 'other 3)"),
        "(2 (#:x 2 other 3))"
    );
    // The names used inside cannot be seen by the body.
    assert_eq!(
        run("(define %further 'mine) (define (f #:key x) %further) (f #:x 1)"),
        "mine"
    );
    // Mistakes in the parameters are said where they are.
    assert!(
        run("(define (f #:key a #:optional b) a)").contains("in the order"),
        "{}",
        run("(define (f #:key a #:optional b) a)")
    );
    assert!(run("(define (f #:width a) a)").contains("#:width is not one of"));
}

#[test]
fn a_module_keeps_its_own_names() {
    let mut vm = Vm::new();
    let shapes = r#"
        (module shapes (export area describe-shape))
        ;; Uses what is defined further down.
        (define (area s) (* (side s) (side s) factor))
        (define (describe-shape s) (string-append "a square of " (number->string (area s))))
        (define factor 1)
        (define-record-type square (make-square side) square? (side side))
        (define-syntax twice (syntax-rules () ((_ x) (* 2 x))))
        (define (double-area s) (twice (area s)))
        (define counter 0)
        (define (count!) (set! counter (+ counter 1)) counter)
    "#;
    run_in(&mut vm, shapes);
    assert_eq!(
        run_in(&mut vm, "shapes:count!"),
        "#<procedure shapes:count!>"
    );
    // Exported names are plain; the others have the module's name before
    // them and are not there by their short names.
    assert_eq!(run_in(&mut vm, "(area (shapes:make-square 3))"), "9");
    assert_eq!(
        run_in(&mut vm, "(describe-shape (shapes:make-square 2))"),
        "\"a square of 4\""
    );
    assert!(run_in(&mut vm, "factor").contains("unbound variable: factor"));
    assert!(run_in(&mut vm, "(make-square 1)").contains("unbound variable: make-square"));
    assert_eq!(
        run_in(&mut vm, "(shapes:double-area (shapes:make-square 1))"),
        "2"
    );
    assert_eq!(
        run_in(&mut vm, "(procedure-name shapes:double-area)"),
        "shapes:double-area"
    );
    assert!(run_in(&mut vm, "(describe 'shapes:factor)").contains("shapes:factor"));

    // Another module may have names of the same short names.
    run_in(
        &mut vm,
        "(module other (export other-area)) (define factor 100) (define (other-area) factor)",
    );
    assert_eq!(
        run_in(&mut vm, "(list (other-area) shapes:factor)"),
        "(100 1)"
    );

    // Code from elsewhere can work inside the module: redefine a private
    // procedure, add one, and assign to a private variable.
    run_in(
        &mut vm,
        "(in-module shapes (define factor 10) (define (helper) (* factor 3)))",
    );
    assert_eq!(run_in(&mut vm, "(area (shapes:make-square 1))"), "10");
    assert_eq!(run_in(&mut vm, "(shapes:helper)"), "30");
    assert!(run_in(&mut vm, "helper").contains("unbound variable: helper"));
    assert_eq!(run_in(&mut vm, "(shapes:count!) (shapes:count!)"), "2");
    assert_eq!(run_in(&mut vm, "shapes:counter"), "2");

    // Mistakes are said.
    assert!(
        run_in(&mut vm, "(module one) (define a 1) (module two)").contains("is a module already")
    );
    assert!(run_in(&mut vm, "(in-module nowhere 1)").contains("there is no module"));
    assert!(run_in(&mut vm, "(list (module x))").contains("only allowed at the top level"));
    assert!(run_in(&mut vm, "(module x (exports a))").contains("(export name ...)"));

    // The form of the module evaluated again by itself, as from its
    // buffer: what the module keeps to itself stays so, and a name that
    // the form now exports is a plain one from then on.
    run_in(
        &mut vm,
        "(in-module shapes (module shapes (export area describe-shape helper)))",
    );
    run_in(&mut vm, "(in-module shapes (define factor 2))");
    assert_eq!(run_in(&mut vm, "(area (shapes:make-square 1))"), "2");
    assert!(run_in(&mut vm, "factor").contains("unbound variable: factor"));
    run_in(&mut vm, "(in-module shapes (define (helper) 'plain))");
    assert_eq!(run_in(&mut vm, "(helper)"), "plain");

    // Data that is evaluated is of no text, and makes no module of all
    // data that is evaluated after it.
    assert!(run_in(&mut vm, "(eval '(module stray))").contains("belongs to the text"));
    assert_eq!(run_in(&mut vm, "(eval '(define loose 1)) loose"), "1");
}

#[test]
fn a_module_read_as_one_text_keeps_its_own_names_too() {
    // `load` hands the whole text of a file to eval-string, which compiles
    // its forms together and not one by one.
    let mut vm = Vm::new();
    let text = "(module whole (export whole-f)) (define (whole-f) (whole-g)) (define (whole-g) 1)";
    assert_eq!(
        run_in(&mut vm, &format!("(eval-string {text:?}) (whole-f)")),
        "1"
    );
    assert_eq!(
        run_in(&mut vm, "(list (bound? 'whole-g) (bound? 'whole:whole-g))"),
        "(#f #t)"
    );
    // Read again, as when the file is loaded again: the same names are
    // defined anew, and who called the old ones calls the new.
    let again = text.replace("(define (whole-g) 1)", "(define (whole-g) 2)");
    assert_eq!(
        run_in(&mut vm, &format!("(eval-string {again:?}) (whole-f)")),
        "2"
    );
    assert_eq!(run_in(&mut vm, "(bound? 'whole-g)"), "#f");
}

#[test]
fn a_macro_means_the_names_of_the_module_it_was_defined_in() {
    let mut vm = Vm::new();
    run_in(
        &mut vm,
        "(module makers (export with-double define-doubled))
         (define (helper x) (* 2 x))
         (define-syntax with-double (syntax-rules () ((_ x) (helper x))))
         (define-syntax define-doubled
           (syntax-rules () ((_ name x) (define name (helper x)))))",
    );
    // Used where there is no module: its private helper is still its own.
    assert_eq!(run_in(&mut vm, "(with-double 3)"), "6");
    assert_eq!(run_in(&mut vm, "(define-doubled six 3) six"), "6");

    // Used in a module that has a private name of the same short name:
    // the macro's helper is that of its own module, and a name that the
    // user of the macro wrote is of the user's.
    run_in(
        &mut vm,
        "(module users (export use-it use-own))
         (define (helper x) (list 'mine x))
         (define (use-it) (with-double 4))
         (define (use-own) (helper 4))
         (define-doubled ten 5)",
    );
    assert_eq!(run_in(&mut vm, "(use-it)"), "8");
    assert_eq!(run_in(&mut vm, "(use-own)"), "(mine 4)");
    assert_eq!(run_in(&mut vm, "ten"), "10");

    // A macro from outside the module does not take the module's private
    // names for those of its own text.
    run_in(
        &mut vm,
        "(define (shout x) (list 'top x))
         (define-syntax shouted (syntax-rules () ((_ x) (shout x))))",
    );
    run_in(
        &mut vm,
        "(module quiet (export whisper))
         (define (shout x) (list 'quiet x))
         (define (whisper) (shouted 1))",
    );
    assert_eq!(run_in(&mut vm, "(whisper)"), "(top 1)");

    // What the compiler itself writes, as for keyword parameters, is not
    // taken over by a module's private names either.
    run_in(
        &mut vm,
        "(module odd (export keyed))
         (define (vector-ref v i) 'mine)
         (define (keyed #:key (a 1) (b 2)) (list a b))",
    );
    assert_eq!(run_in(&mut vm, "(keyed #:b 5)"), "(1 5)");
}

#[test]
fn in_module_makes_private_what_the_file_would() {
    let mut vm = Vm::new();
    run_in(
        &mut vm,
        "(define-syntax define-thing
           (syntax-rules () ((_ name value) (define name value))))",
    );
    run_in(&mut vm, "(module things (export shown)) (define (shown) 1)");
    // A plain definition is private; what another form defines is public,
    // as in the file, and so is a name that is exported.
    run_in(
        &mut vm,
        "(in-module things
           (define hidden 1)
           (define-thing made 2)
           (define (shown) (+ hidden made)))",
    );
    assert_eq!(
        run_in(
            &mut vm,
            "(list (bound? 'hidden) (bound? 'things:hidden) (bound? 'made) (bound? 'things:made))"
        ),
        "(#f #t #t #f)"
    );
    assert_eq!(run_in(&mut vm, "(shown)"), "3");
    assert_eq!(run_in(&mut vm, "(bound? 'things:shown)"), "#f");
}

#[test]
fn ports_read_and_write_strings_and_bytes() {
    // Output goes where it went, unless a port is given or current-output-port
    // is made another for a while.
    assert_eq!(
        run(r#"(with-output-to-string (lambda () (display "a") (write "b") (newline)))"#),
        "\"a\\\"b\\\"\\n\""
    );
    assert_eq!(
        run(r#"(define out (open-output-string))
               (display 1 out) (write-char #\- out) (write-string "two" out)
               (get-output-string out)"#),
        "\"1-two\""
    );
    assert_eq!(
        run(r#"(define out (open-output-string))
               (list (with-output-to-string
                       (lambda () (parameterize ((current-output-port out)) (display "in"))))
                     (get-output-string out))"#),
        "(\"\" \"in\")"
    );
    // Reading chars, lines and data.
    assert_eq!(
        run(
            r#"(define in (open-input-string "ab\ncd (1 \"x\" #(2)) rest"))
               (list (read-char in) (peek-char in) (read-line in) (read-string 2 in)
                     (read in) (read in) (eof-object? (read in)))"#
        ),
        "(#\\a #\\b \"b\" \"cd\" (1 \"x\" #(2)) rest #t)"
    );
    assert_eq!(
        run(
            r#"(parameterize ((current-input-port (open-input-string "42 x")))
                 (list (read) (read)))"#
        ),
        "(42 x)"
    );
    // Errors of reading and of files say which they are.
    assert_eq!(
        run(r#"(read-error? (guard (e (#t e)) (read (open-input-string ")"))))"#),
        "#t"
    );
    assert_eq!(
        run(
            r#"(list (file-error? (guard (e (#t e)) (open-input-file "/no/such/file")))
                     (file-error? (guard (e (#t e)) (error "other"))))"#
        ),
        "(#t #f)"
    );
    // Bytes, and text as bytes.
    assert_eq!(
        run(r#"(define out (open-output-bytevector))
               (write-u8 1 out) (write-bytevector (bytevector 2 3 4) out 1)
               (define in (open-input-bytevector (get-output-bytevector out)))
               (list (read-u8 in) (read-bytevector 5 in) (eof-object? (read-u8 in))
                     (utf8->string (string->utf8 "λx")) #u8(255 0))"#),
        "(1 #u8(3 4) #t \"λx\" #u8(255 0))"
    );
    // A closed port is closed.
    assert!(
        run(r#"(define p (open-input-string "x")) (close-port p) (read-char p)"#)
            .contains("closed")
    );
}

#[test]
fn complex_numbers() {
    // Reading and writing.
    assert_eq!(
        run(
            "(list 1+2i 1.5-2.5i +i -i +2i 1e2+1e-1i (string->number \"3-4i\") (string->number \"i\"))"
        ),
        "(1.0+2.0i 1.5-2.5i +1.0i -1.0i +2.0i 100.0+0.1i 3.0-4.0i #f)"
    );
    assert_eq!(
        run("(list 1+0i (number->string 1+2i))"),
        "(1.0 \"1.0+2.0i\")"
    );
    assert_eq!(
        run(
            "(list (number? 1+2i) (complex? 1+2i) (real? 1+2i) (real? 1.5) (rational? 1+2i) (exact? 1+2i) (inexact? 1+2i) (integer? +i))"
        ),
        "(#t #t #f #t #f #f #t #f)"
    );
    // Arithmetic.
    assert_eq!(
        run(
            "(list (+ 1+2i 3-1i) (- 1+2i 1+2i) (* 1+2i 3-1i) (/ 1+2i 3-1i) (* 2 1+2i) (/ 1+2i 2) (- +i) (/ +i))"
        ),
        "(4.0+1.0i 0.0 5.0+5.0i 0.1+0.7000000000000001i 2.0+4.0i 0.5+1.0i -1.0i -1.0i)"
    );
    assert_eq!(
        run(
            "(list (= 1+2i 1+2i) (= 1+2i 1+3i) (= 1.0 1+2i) (equal? 1+2i 1+2i) (eqv? 1+2i 1+2i) (eq? 1+2i 1+2i))"
        ),
        "(#t #f #f #t #t #f)"
    );
    // Parts.
    assert_eq!(
        run(
            "(list (real-part 3+4i) (imag-part 3+4i) (magnitude 3+4i) (angle +i) (conjugate 3+4i) (real-part 5) (imag-part 5) (magnitude -5) (angle -1))"
        ),
        "(3.0 4.0 5.0 1.5707963267948966 3.0-4.0i 5 0 5 3.141592653589793)"
    );
    assert_eq!(
        run(
            "(list (make-rectangular 1 2) (make-rectangular 1.5 0) (make-polar 2 0) (magnitude (make-polar 2 1.0)))"
        ),
        "(1.0+2.0i 1.5 2 2.0)"
    );
    // Functions.
    assert_eq!(
        run(
            "(list (sqrt -4) (sqrt -4.0) (sqrt 3+4i) (square +i) (expt +i 2) (expt 1+i 4) (expt -8 1/3))"
        ),
        "(+2.0i +2.0i 2.0+1.0i -1.0 -1.0 -4.0 1.0+1.732050807568877i)"
    );
    // Euler's identity, within rounding.
    assert_eq!(
        run("(let ((z (+ (exp (* +i 3.141592653589793)) 1))) (< (magnitude z) 1e-15))"),
        "#t"
    );
    assert_eq!(
        run(
            "(let ((z (exp (make-rectangular 0 (/ 3.141592653589793 2))))) (list (< (abs (real-part z)) 1e-15) (imag-part z)))"
        ),
        "(#t 1.0)"
    );
    assert_eq!(
        run("(list (log -1) (exact->inexact (magnitude (log +i))))"),
        "(+3.141592653589793i 1.5707963267948966)"
    );
    assert_eq!(
        run("(list (asin 2) (acos 2))"),
        "(1.5707963267948966-1.3169578969248166i +1.3169578969248166i)"
    );
    // Roots of unity add up to nothing.
    assert_eq!(
        run("(let loop ((k 0) (sum 0.0))
               (if (= k 8)
                   (< (magnitude sum) 1e-12)
                   (loop (+ k 1) (+ sum (exp (* +i 2 3.141592653589793 (/ k 8)))))))"),
        "#t"
    );
    // Hash tables use them as keys.
    assert_eq!(
        run("(let ((t (make-hash-table))) (hash-table-set! t 1+2i 'a) (hash-table-ref t 1+2i))"),
        "a"
    );
    // Ordering is for real numbers.
    assert!(run("(< 1+2i 3)").contains("real number"));
    assert!(run("(exact 1+2i)").contains("no exact complex"));
}

/// What each of some expressions gives, held against what it should.
fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        assert_eq!(run(source), *expected, "{source}");
    }
}

/// Each of some expressions is an error whose message has a text in it.
fn check_errors(cases: &[(&str, &str)]) {
    for (source, part) in cases {
        let result = run(source);
        assert!(
            result.starts_with("error") && result.contains(part),
            "{source} gave {result}"
        );
    }
}

#[test]
fn integers_at_the_edge_of_64_bits_go_on_as_big_ones() {
    check(&[
        ("(- -9223372036854775808)", "9223372036854775808"),
        ("(abs -9223372036854775808)", "9223372036854775808"),
        ("(quotient -9223372036854775808 -1)", "9223372036854775808"),
        ("(/ -9223372036854775808 -1)", "9223372036854775808"),
        ("(+ 9223372036854775807 1)", "9223372036854775808"),
        ("(- (+ 9223372036854775807 1) 1)", "9223372036854775807"),
        ("(exact? (- (+ 9223372036854775807 1) 1))", "#t"),
        ("(* 4294967296 4294967296)", "18446744073709551616"),
    ]);
}

#[test]
fn division_with_remainders_of_every_kind_of_integer() {
    check(&[
        // Truncating and flooring differ where the signs do.
        (
            "(list (quotient -7 2) (remainder -7 2) (modulo -7 2))",
            "(-3 -1 1)",
        ),
        (
            "(list (quotient 7 -2) (remainder 7 -2) (modulo 7 -2))",
            "(-3 1 -1)",
        ),
        (
            "(list (quotient -7 -2) (remainder -7 -2) (modulo -7 -2))",
            "(3 -1 -1)",
        ),
        (
            "(call-with-values (lambda () (floor/ -7 2)) list)",
            "(-4 1)",
        ),
        (
            "(call-with-values (lambda () (truncate/ -7 2)) list)",
            "(-3 -1)",
        ),
        // Big ones.
        (
            "(list (quotient (expt 10 30) 7) (remainder (expt 10 30) 7))",
            "(142857142857142857142857142857 1)",
        ),
        ("(modulo (- (expt 10 30)) 7)", "6"),
        ("(remainder (- (expt 10 30)) 7)", "-1"),
        // With a float, what is left over is not lost in the rounding of
        // the quotient.
        // Ten to the twentieth is one more than a multiple of three.
        ("(remainder 1e20 3.0)", "1.0"),
        ("(modulo -7.0 2)", "1.0"),
        ("(remainder -7.0 2)", "-1.0"),
        ("(quotient 7.0 2)", "3.0"),
        ("(floor-quotient -7.0 2)", "-4.0"),
    ]);
    check_errors(&[
        ("(quotient 5 0)", "division by zero"),
        ("(modulo 5.0 0)", "division by zero"),
        ("(/ 5 0)", "division by zero"),
        ("(/ 1/2 0)", "division by zero"),
        ("(/ 0)", "division by zero"),
        ("(/ 1+2i 0)", "division by zero"),
        // An exact number that is no integer, though the float nearest
        // to it is whole.
        (
            "(quotient (/ (+ (* 3 (expt 10 30)) 1) 3) 7)",
            "expected integers",
        ),
        ("(quotient 1/2 1)", "expected integers"),
        ("(quotient 5 0.5)", "expected integers"),
        ("(quotient 5 +nan.0)", "expected integers"),
        ("(remainder +inf.0 2)", "expected integers"),
    ]);
    // A float zero divides as floats do.
    check(&[("(/ 1.0 0.0)", "+inf.0"), ("(/ 1+2i 0.0)", "+inf.0+inf.0i")]);
}

#[test]
fn exact_numbers_have_a_largest_size() {
    // A loop that squares would else take all memory, in steps that
    // nothing interrupts.
    check_errors(&[
        (
            "(let loop ((x 3) (n 0)) (if (< n 100) (loop (* x x) (+ n 1)) x))",
            "too large for an exact number",
        ),
        ("(expt 2 (expt 2 40))", "too large for an exact number"),
        ("(expt 2 (- (expt 2 40)))", "too large for an exact number"),
        ("(expt 3 5000000)", "too large for an exact number"),
        ("(/ 1 (expt 7 400000))", "too large for an exact number"),
    ]);
    check(&[
        // What stays small is not refused for the size of the power.
        ("(expt 1 (expt 10 30))", "1"),
        ("(expt -1 (+ (expt 10 30) 1))", "-1"),
        ("(expt 0 (expt 10 30))", "0"),
        ("(expt 2.0 (expt 2 40))", "+inf.0"),
        // Up to the size, all is as before.
        (
            "(= (expt 2 1000000) (* (expt 2 500000) (expt 2 500000)))",
            "#t",
        ),
        ("(= (/ (expt 3 600000) (expt 3 599999)) 3)", "#t"),
        ("(= (- (+ (expt 3 600000) 1) (expt 3 600000)) 1)", "#t"),
        // Text that would be a number too large is no number.
        ("(string->number \"#e1e999999999\")", "#f"),
        ("(string->number \"#e1e4294967296\")", "#f"),
        ("(string->number \"#e1e-4294967296\")", "#f"),
        ("(string->number (make-string 400000 #\\9))", "#f"),
        ("(string->number \"#e1.5e3\")", "1500"),
        ("(string->number \"#e1e-3\")", "1/1000"),
        // An exponent beyond what a float holds is an infinity or zero.
        ("(string->number \"1e99999999999999999999\")", "+inf.0"),
        ("(string->number \"1e-99999999999999999999\")", "0.0"),
        ("(string->number \"1e400\")", "+inf.0"),
    ]);
    assert!(run("#e1e999999999").starts_with("error"));
}

#[test]
fn large_exact_numbers_through_functions_of_floats() {
    // The number itself is beyond what a float holds, and what is asked
    // of it is not.
    let close = |source: &str, expected: f64| {
        let result: f64 = run(source).parse().unwrap_or_else(|_| panic!("{source}"));
        assert!(
            ((result - expected) / expected).abs() < 1e-12,
            "{source} gave {result}"
        );
    };
    close("(sqrt (* 2 (expt 10 400)))", 2f64.sqrt() * 1e200);
    close("(sqrt (/ 2 (expt 10 400)))", 2f64.sqrt() * 1e-200);
    close("(log (expt 10 400))", 400.0 * 10f64.ln());
    close("(log (/ 1 (expt 10 400)))", -400.0 * 10f64.ln());
    close("(log (/ 3 (expt 10 400)))", 3f64.ln() - 400.0 * 10f64.ln());
    close("(exact->inexact (/ (expt 10 400) (expt 10 399)))", 10.0);
    check(&[
        ("(sqrt (expt 10 400))", &format!("1{}", "0".repeat(200))),
        ("(exact->inexact (expt 10 400))", "+inf.0"),
        ("(< (expt 10 400) +inf.0)", "#t"),
        ("(< 1e300 (expt 10 400))", "#t"),
        // An integer and a float are held against each other as they
        // are: neither is rounded to the other.
        ("(< 9007199254740993 9007199254740992.0)", "#f"),
        ("(> 9007199254740993 9007199254740992.0)", "#t"),
        ("(= 9007199254740992 9007199254740992.0)", "#t"),
        ("(< 1 1.5)", "#t"),
        ("(< -1 -1.5)", "#f"),
        ("(< 9223372036854775807 9223372036854775808.0)", "#t"),
        ("(> -9223372036854775808 -9223372036854775809.0)", "#f"),
        ("(= -9223372036854775808 -9223372036854775808.0)", "#t"),
        ("(< 5 +nan.0)", "#f"),
    ]);
}

#[test]
fn complex_numbers_where_they_went_wrong() {
    check(&[
        ("(zero? +i)", "#f"),
        ("(zero? 0)", "#t"),
        // Beyond where the sine and the cosine are infinities.
        ("(tan +1000i)", "+1.0i"),
        ("(tan -1000i)", "-1.0i"),
        ("(tan 0)", "0"),
        // An exact integer power is exact in floats where the base is.
        ("(expt +i 4194304)", "1.0"),
        ("(expt +i 2)", "-1.0"),
        ("(expt +2i -2)", "-0.25"),
        // In a radix where i is a digit, it is one.
        ("(string->number \"-zi\" 36)", "-1278"),
        ("(string->number \"+i\" 36)", "18"),
        ("(string->number \"+i\")", "+1.0i"),
        ("(string->number \"1e-5\")", "1.0e-5"),
        ("(string->number \"1-5i\")", "1.0-5.0i"),
        ("(number->string 255 16)", "\"ff\""),
        (
            "(number->string (expt 16 20) 16)",
            "\"100000000000000000000\"",
        ),
        ("(number->string 1/3 2)", "\"1/11\""),
        ("(number->string 0.5)", "\"0.5\""),
    ]);
    check_errors(&[
        ("(positive? +i)", "real number"),
        ("(number->string 1+2i 16)", "base ten only"),
        ("(number->string 0.5 2)", "base ten only"),
    ]);
}

#[test]
fn lists_of_numbers_at_even_steps() {
    check(&[
        ("(iota 3)", "(0 1 2)"),
        ("(iota 3 1 2)", "(1 3 5)"),
        ("(iota 3 0 1/2)", "(0 1/2 1)"),
        ("(iota 3 0.5)", "(0.5 1.5 2.5)"),
        (
            "(iota 2 9223372036854775807)",
            "(9223372036854775807 9223372036854775808)",
        ),
    ]);
    check_errors(&[
        ("(iota 3 'a)", "expected a number, got a"),
        ("(iota 3 0 +i)", "real number"),
        ("(iota 1000000000000)", "more than can be made at once"),
        (
            "(make-vector 1000000000000000000)",
            "more than can be made at once",
        ),
        (
            "(make-bytevector 1000000000000000000)",
            "more than can be made at once",
        ),
        (
            "(make-string 1000000000000000000)",
            "more than can be made at once",
        ),
        (
            "(make-list 1000000000000000000)",
            "more than can be made at once",
        ),
        ("(random (expt 10 30))", "an integer of 64 bits at most"),
    ]);
}

#[test]
fn ports_that_are_closed_and_text_that_cannot_be_read() {
    check(&[
        // The console is the output of everyone: closing it closes nothing.
        (
            "(close-port (current-output-port)) (display \"still here\") (output-port-open? (current-output-port))",
            "#t",
        ),
        (
            "(call-with-port (current-output-port) (lambda (port) (display 1 port))) (display 2) 'written",
            "written",
        ),
        // Closing twice is closing once.
        (
            "(let ((p (open-input-string \"abc\"))) (close-port p) (close-port p) (input-port-open? p))",
            "#f",
        ),
        (
            "(let ((p (open-output-string))) (write-string \"kept\" p) (close-output-port p) (get-output-string p))",
            "\"kept\"",
        ),
        // A line ends in a newline or in a return and a newline, and a
        // return before that is part of the line.
        (
            "(let ((p (open-input-string \"a\\r\\r\\nb\\r\\nc\"))) (list (read-line p) (read-line p) (read-line p) (eof-object? (read-line p))))",
            "(\"a\\r\" \"b\" \"c\" #t)",
        ),
        // After what could not be read, nothing more is read: not what
        // is left of it, in pieces, as if that were data.
        (
            "(let ((p (open-input-string \"#<bad> 7\"))) (guard (e (#t #f)) (read p)) (read p))",
            "#<eof>",
        ),
        (
            "(let ((p (open-input-string \"(define x \\\"a\\\\qb\\\") (define y 2)\")))
               (guard (e (#t #f)) (read p))
               (read p))",
            "#<eof>",
        ),
        (
            "(let ((p (open-input-string \"(1 2) åäö #<bad>\")))
               (list (read p) (read p) (guard (e (#t 'error)) (read p)) (eof-object? (read p))))",
            "((1 2) åäö error #t)",
        ),
        (
            "(let ((p (open-input-string \"1 (2\"))) (list (read p) (guard (e (#t 'failed)) (read p)) (eof-object? (read p))))",
            "(1 failed #t)",
        ),
    ]);
    check_errors(&[
        (
            "(let ((p (open-input-string \"abc\"))) (close-port p) (read-char p))",
            "the port is closed",
        ),
        (
            "(let ((p (open-output-string))) (close-port p) (write-string \"x\" p))",
            "the port is closed",
        ),
        (
            "(close-input-port (open-output-string))",
            "expected an input port",
        ),
        (
            "(close-output-port (open-input-string \"\"))",
            "expected an output port",
        ),
        ("(display \"x\" (if #f #f))", "port"),
        ("(read-char (open-output-string))", "a textual input port"),
        ("(read-u8 (open-input-string \"a\"))", "a binary input port"),
        ("(open-input-file \"/dev/zero\")", "it is not a file"),
        ("(open-input-file \"/nonexistent/file\")", "cannot read"),
        ("(read (open-input-string \"\\n\\n  (1 2\"))", "of the port"),
        (
            "(define current-output-port 5) (display 1)",
            "not the parameter that holds a port",
        ),
    ]);
    // A file that is not text in UTF-8 is not made to look like it.
    let dir = std::env::temp_dir().join(format!("amacs-scheme-ports-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("latin1.txt");
    std::fs::write(&file, b"caf\xe9\n").unwrap();
    let name = file.display().to_string();
    assert!(run(&format!("(open-input-file {name:?})")).contains("is not text in UTF-8"));
    assert_eq!(
        run(&format!(
            "(let ((p (open-binary-input-file {name:?}))) (bytevector-length (read-bytevector 10 p)))"
        )),
        "5"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_object_is_no_larger_for_the_numbers_of_any_size() {
    // Every pair, string and closure is an object: two big integers in
    // each would double them all.
    assert!(std::mem::size_of::<amacs_scheme::Object>() <= 40);
}

#[test]
fn fold_case_lasts_to_the_end_of_the_text() {
    // Each form of a text is read when the ones before it have run.
    check(&[
        ("#!fold-case (DEFINE X 1) (DEFINE Y 2) (LIST X Y)", "(1 2)"),
        (
            "#!fold-case (define A 1) #!no-fold-case (define B 2) (list a B)",
            "(1 2)",
        ),
        (
            "(let ((p (open-input-string \"#!fold-case ABC DEF #!no-fold-case GHI\"))) (list (read p) (read p) (read p)))",
            "(abc def GHI)",
        ),
        ("(eval-string \"#!fold-case (DEFINE Z 5) (+ Z 1)\")", "6"),
    ]);
    // A name that only starts like the directive is not it.
    assert!(run("(read-from-string \"#!fold-cases\")").starts_with("error"));
    assert!(run("(DEFINE X 1)").contains("unbound variable"));
}

#[test]
fn symbols_are_written_so_that_any_reader_takes_them() {
    check(&[
        // What is an identifier as R7RS writes them has no bars.
        ("(list '+foo '-. '... 'e1 'a.b '->x)", "(+foo -. ... e1 a.b ->x)"),
        // What would be read as something else is between bars, and so is
        // what starts as a number does, which this reader takes as a
        // symbol and another need not.
        (
            "(with-output-to-string (lambda () (write (map string->symbol '(\"1\" \"+i\" \"a b\" \"\" \".\" \"1/2\" \"#t\" \"1+\" \"2nd\" \"+inf.x\")))))",
            "\"(|1| |+i| |a b| || |.| |1/2| |#t| |1+| |2nd| |+inf.x|)\"",
        ),
        // Read without bars, they are symbols here all the same.
        ("(map symbol? (list '1+ '2nd '+inf.x))", "(#t #t #t)"),
        // Written and read again, each is the symbol that it was.
        (
            "(let ((names '(\"1+\" \"2nd\" \"1\" \"+i\" \"a b\" \"\" \".\" \"x\\\\y\" \"#:key\" \"-\" \"+.5\" \"a|b\")))
               (equal? (map string->symbol names)
                       (map (lambda (name)
                              (read-from-string
                               (with-output-to-string
                                 (lambda () (write (string->symbol name))))))
                            names)))",
            "#t",
        ),
    ]);
}

#[test]
fn keywords_and_what_is_left_to_the_rest() {
    check(&[
        // The value after a keyword that is left to the rest is left with
        // it, also where it looks like a keyword that is known.
        (
            "((lambda (#:key x #:rest more) (list x more)) #:label #:x 3)",
            "(#f (#:label #:x 3))",
        ),
        (
            "((lambda (#:key x #:rest more) (list x more)) #:label 1 #:x 3)",
            "(3 (#:label 1 #:x 3))",
        ),
        (
            "((lambda (#:key x #:rest more) (list x more)) 'a #:x 3)",
            "(3 (a #:x 3))",
        ),
        // The same keyword twice: the last one counts.
        ("((lambda (#:key x) x) #:x 1 #:x 2)", "2"),
        // A default sees the parameters before it.
        (
            "((lambda (a #:optional (b (* a 2)) #:key (c (+ a b))) (list a b c)) 1)",
            "(1 2 3)",
        ),
        (
            "((lambda (a #:optional (b (* a 2)) #:key (c (+ a b))) (list a b c)) 1 5 #:c 0)",
            "(1 5 0)",
        ),
        // Through apply, and with definitions in the body.
        (
            "(define (f #:key (a 1) (b 2)) (define c (+ a b)) c) (apply f '(#:b 10))",
            "11",
        ),
        ("(module? 'no-such-module)", "#f"),
        ("(module there) (module? 'there)", "#t"),
        ("(module? \"there\")", "#f"),
    ]);
    check_errors(&[
        (
            "(%keyword-arguments '() 4611686018427387904 '() #f #f)",
            "a count of parameters",
        ),
        ("((lambda (#:key x) x) #:x)", "needs a value"),
    ]);
}

#[test]
fn a_record_type_written_as_a_list_is_private_to_its_module() {
    let mut vm = Vm::new();
    run_in(
        &mut vm,
        "(module shapes2 (export corner))
         (define-record-type (point extra) (make-point x y) point? (x point-x) (y point-y))
         (define (corner) (point-x (make-point 1 2)))",
    );
    assert_eq!(run_in(&mut vm, "(corner)"), "1");
    assert_eq!(
        run_in(
            &mut vm,
            "(list (bound? 'make-point) (bound? 'point) (bound? 'shapes2:point))"
        ),
        "(#f #f #t)"
    );
}

#[test]
fn comparing_without_regard_to_case_is_comparing_what_is_folded() {
    check(&[
        ("(string-ci=? \"Maß\" \"MASS\")", "#t"),
        (
            "(string=? (string-foldcase \"Maß\") (string-foldcase \"MASS\"))",
            "#t",
        ),
        ("(string-ci=? \"ΣΑΣ\" \"σας\")", "#t"),
        ("(string-ci<? \"apple\" \"Banana\")", "#t"),
        ("(string-ci=? \"abc\" \"ABD\")", "#f"),
    ]);
}

#[test]
fn the_environment_is_read_whatever_bytes_it_holds() {
    // A variable whose value is not text does not end the program.
    assert_eq!(run("(pair? (get-environment-variables))"), "#t");
    assert_eq!(run("(string? (car (command-line)))"), "#t");
}

#[test]
fn fractions_of_many_digits_are_compared_hashed_and_made_simple() {
    check(&[
        // Two fractions that are near each other: compared by their
        // continued fractions, as the library does, this took a call
        // inside a call for each term, and all the stack.
        (
            "(let* ((p (expt 3 63093)) (q (expt 2 99686)) (f (/ p q)) (g (/ (+ p 2) (+ q 1))))
               (list (< f g) (> f g) (= f g) (= f f) (eqv? f g) (eqv? f (/ p q))
                     (= (max f g) g) (equal? (min f g) f)))",
            "(#f #t #f #t #f #t #f #f)",
        ),
        // And as the key of a table.
        (
            "(let* ((f (/ (expt 3 63093) (expt 2 99686))) (t (make-hash-table)))
               (hash-table-set! t f 'found)
               (list (hash-table-ref t (/ (expt 3 63093) (expt 2 99686)) #f)
                     (hash-table-ref t (/ f 2) #f)))",
            "(found #f)",
        ),
        (
            "(list (< 1/3 1/2) (< -1/2 1/3) (< 1/2 -1/3) (> 7/3 2) (= 2/4 1/2) (< -1/2 -1/3))",
            "(#t #t #f #t #t #t)",
        ),
        ("(list (< 1/3 0.5) (= 1/2 0.5) (> 1/3 0.33))", "(#t #t #t)"),
        // The simplest fraction, in a loop and with integers.
        ("(rationalize 3/10 1/10)", "1/3"),
        ("(rationalize -3/10 1/10)", "-1/3"),
        ("(rationalize 1/4 1/12)", "1/3"),
        ("(rationalize 5 1/2)", "5"),
        ("(rationalize 1/3 1)", "0"),
        ("(rationalize 314/100 1/100)", "22/7"),
        ("(rationalize .3 1/10)", "0.3333333333333333"),
        (
            "(let ((x (/ (expt 3 5000) (+ (expt 2 7000) 1)))) (= (rationalize x 0) x))",
            "#t",
        ),
        ("(nan? (rationalize 1.0 +nan.0))", "#t"),
    ]);
}

#[test]
fn an_integer_with_a_fraction_and_small_with_large_stay_in_lowest_terms() {
    check(&[
        (
            "(list (+ 3 1/2) (+ 1/2 3) (- 3 1/2) (- 1/2 3) (* 4 3/8) (* 3/8 4) (* 0 3/8) (* -6 5/9))",
            "(7/2 7/2 5/2 -5/2 3/2 3/2 0 -10/3)",
        ),
        (
            "(list (/ 3/4 6) (/ 6 3/4) (/ -3/4 6) (/ 6 -3/4) (/ 3 -6) (/ -3 -6) (/ 0 5/7) (/ 5/7 5))",
            "(1/8 8 -1/8 -8 -1/2 1/2 0 1/7)",
        ),
        (
            "(list (- 1/2) (abs -1/2) (magnitude -7/3) (- (expt 2 70)) (abs (- (expt 2 70))))",
            "(-1/2 1/2 7/3 -1180591620717411303424 1180591620717411303424)",
        ),
        ("(- (- (expt 2 63)))", "9223372036854775808"),
        ("(- (expt 2 63))", "-9223372036854775808"),
        (
            "(list (round 1/2) (round 3/2) (round 5/2) (round -1/2) (round -3/2) (round 7/3) (round -7/3) (round 8/3))",
            "(0 2 2 0 -2 2 -2 3)",
        ),
        (
            "(list (gcd 12 18) (gcd -12 18) (gcd 0 5) (gcd 5 0) (gcd) (gcd (expt 3 1000) 6) (gcd 6 (expt 3 1000)))",
            "(6 6 5 5 0 3 3)",
        ),
        (
            "(list (lcm 4 6) (lcm -4 6) (lcm 0 5) (lcm) (lcm 3))",
            "(12 12 0 1 3)",
        ),
        (
            "(let ((x (expt 3 300))) (list (sqrt 9/4) (sqrt 16) (= (sqrt (* x x)) x)))",
            "(3/2 4 #t)",
        ),
        // Quick where it was slow: a short number with a long one.
        (
            "(let ((x (expt 3 630930))) (list (= (numerator (/ 1 x)) 1) (= (gcd x 2) 1) (= (denominator (+ x 1/2)) 2)))",
            "(#t #t #t)",
        ),
    ]);
    check_errors(&[(
        "(lcm (expt 2 1000000) (expt 3 40000))",
        "too large for an exact number",
    )]);
}

#[test]
fn the_negative_zero_keeps_its_sign() {
    check(&[
        ("(- 0.0)", "-0.0"),
        ("(+ -0.0)", "-0.0"),
        ("(apply + (list -0.0 -0.0))", "-0.0"),
        ("(* -0.0)", "-0.0"),
        ("(- 5)", "-5"),
        ("(+)", "0"),
        ("(*)", "1"),
    ]);
}

#[test]
fn numbers_as_large_as_may_be_are_read_back_and_larger_ones_are_not_names() {
    check(&[
        // Three and a third bits to the digit, not four.
        (
            "(let ((x (expt 3 550000))) (= (string->number (number->string x)) x))",
            "#t",
        ),
        (
            "(let ((x (- (expt 2 1000000)))) (= (read (open-input-string (number->string x))) x))",
            "#t",
        ),
        ("(string->number (make-string 400000 #\\9))", "#f"),
        ("(string->number \"#e1e349525\")", "#f"),
        ("(= (string->number \"#e1e300000\") (expt 10 300000))", "#t"),
        ("(string->number \"#e1.5e-3\")", "3/2000"),
        ("(string->number \"#e-2.50e2\")", "-250"),
        ("(list '+ '- (symbol? '1+) 6/4 -6/4)", "(+ - #t 3/2 -3/2)"),
    ]);
    check_errors(&[(
        "(read (open-input-string (make-string 400000 #\\9)))",
        "too large for an exact number",
    )]);
}

#[test]
fn roots_and_logarithms_of_numbers_beyond_the_floats_and_complex_ones_near_the_largest() {
    check(&[
        ("(sqrt (- (expt 10 400)))", "+1.0e+200i"),
        ("(sqrt (- (/ 1 (expt 10 400))))", "+1.0e-200i"),
        ("(sqrt -4)", "+2.0i"),
        (
            "(let ((z (log (- (expt 10 400))))) (list (< 921.0 (real-part z) 921.1) (= (imag-part z) (acos -1))))",
            "(#t #t)",
        ),
        ("(log -1)", "+3.141592653589793i"),
        ("(/ 1e308+1e308i 1e308+1e308i)", "1.0"),
        (
            "(let ((z (sqrt 1e308+1e308i))) (list (< 1.09e154 (real-part z) 1.10e154) (< 4.5e153 (imag-part z) 4.6e153)))",
            "(#t #t)",
        ),
        ("(/ 4+2i 2)", "2.0+1.0i"),
        ("(nan? (angle +nan.0))", "#t"),
    ]);
}

#[test]
fn a_parameter_has_the_value_of_the_code_that_runs() {
    check(&[
        // A coroutine that yields inside parameterize takes the value
        // with it: who resumed it has the one from before, and the
        // coroutine has its own again when it goes on.
        (
            "(define p (make-parameter 'outer))
             (define c (make-coroutine
                        (lambda ()
                          (parameterize ((p 'inner))
                            (yield (p))
                            (yield (p)))
                          (p))))
             (let* ((a (coroutine-resume c)) (b (p))
                    (d (coroutine-resume c)) (e (p))
                    (f (coroutine-resume c)))
               (list a b d e f (p)))",
            "(inner outer inner outer outer outer)",
        ),
        // One that is never gone on with leaves nothing behind.
        (
            "(define p (make-parameter 1))
             (define c (make-coroutine (lambda () (parameterize ((p 2)) (yield 'waiting)))))
             (coroutine-resume c)
             (p)",
            "1",
        ),
        // Each has its own, also of the same parameter and nested.
        (
            "(define p (make-parameter 0))
             (define (counter n)
               (make-coroutine (lambda () (parameterize ((p n)) (yield (p)) (yield (p))))))
             (define a (counter 1))
             (define b (counter 2))
             (parameterize ((p 9))
               (let* ((x (list (coroutine-resume a) (coroutine-resume b) (p)))
                      (y (list (coroutine-resume b) (coroutine-resume a) (p))))
                 (append x y)))",
            "(1 2 9 2 1 9)",
        ),
        // An error in the body, and an escape from it.
        (
            "(define p (make-parameter 1))
             (guard (e (#t 'caught)) (parameterize ((p 2)) (error \"no\")))
             (call/cc (lambda (k) (parameterize ((p 3)) (k 'out))))
             (p)",
            "1",
        ),
        (
            "(define p (make-parameter 10 (lambda (x) (* x 2))))
             (list (p) (parameterize ((p 3)) (p)) (p))",
            "(20 6 20)",
        ),
    ]);
}

#[test]
fn with_output_to_string_takes_what_is_written_to_the_current_port() {
    check(&[
        (
            "(with-output-to-string (lambda () (display \"å\") (write 'b)))",
            "\"åb\"",
        ),
        // Inside another port's time, it is still its own string.
        (
            "(let ((port (open-output-string)))
               (parameterize ((current-output-port port))
                 (display \"before \")
                 (let ((inner (with-output-to-string (lambda () (display \"inside\")))))
                   (display \"after\")
                   (list inner (get-output-string port)))))",
            "(\"inside\" \"before after\")",
        ),
        (
            "(with-output-to-string
               (lambda () (display (with-output-to-string (lambda () (display \"in\")))) (display \"out\")))",
            "\"inout\"",
        ),
    ]);
}

#[test]
fn the_empty_list_the_end_of_a_file_and_nothing_are_keys_apart() {
    check(&[(
        "(let ((t (make-hash-table)))
           (hash-table-set! t '() 'list)
           (hash-table-set! t (eof-object) 'end)
           (hash-table-set! t (if #f #f) 'nothing)
           (list (hash-table-ref t '() #f) (hash-table-ref t (eof-object) #f)
                 (hash-table-ref t (if #f #f) #f) (hash-table-count t)))",
        "(list end nothing 3)",
    )]);
}

#[test]
fn a_long_bytevector_is_written_in_part_and_a_port_is_what_is_flushed() {
    let written = run("(make-bytevector 300000 7)");
    assert!(
        written.len() < 250_000 && written.ends_with("...)"),
        "{}",
        written.len()
    );
    check(&[
        ("(bytevector 1 2 3)", "#u8(1 2 3)"),
        ("(bytevector)", "#u8()"),
        ("(flush-output-port)", "#<void>"),
        ("(flush-output-port (open-output-string))", "#<void>"),
    ]);
    check_errors(&[
        ("(flush-output-port 5)", "an output port"),
        (
            "(flush-output-port (open-input-string \"\"))",
            "an output port",
        ),
    ]);
}

#[test]
fn nothing_is_divided_by_an_exact_zero_and_exact_points_give_exact_numbers() {
    check_errors(&[
        ("(/ 1.5 0)", "division by zero"),
        ("(/ 0.0 0)", "division by zero"),
        ("(/ 1 2.0 0)", "division by zero"),
        ("(/ +i 0)", "division by zero"),
        ("(log 0)", "zero has no logarithm"),
        ("(log 0 2)", "zero has no logarithm"),
        ("(atan 0 0)", "has no angle"),
        ("(expt 0 -1/2)", "zero to a negative power"),
    ]);
    check(&[
        // The float zero is a number that may have been rounded to it.
        (
            "(list (/ 1.5 0.0) (/ -1.5 0.0) (log 0.0))",
            "(+inf.0 -inf.0 -inf.0)",
        ),
        ("(nan? (/ 0.0 0.0))", "#t"),
        (
            "(list (exp 0) (sin 0) (cos 0) (tan 0) (asin 0) (acos 1) (atan 0) (atan 0 5) (log 1) (log 1 10))",
            "(1 0 1 0 0 0 0 0 0 0)",
        ),
        // Not of a float, and not where the result is no fraction.
        (
            "(list (exp 0.0) (cos 0.0) (acos 1.0) (atan 0.0) (log 1.0) (atan 0 -1) (atan 0.0 0))",
            "(1.0 1.0 0.0 0.0 0.0 3.141592653589793 0.0)",
        ),
        (
            "(list (exact? (cos 1)) (exact? (exp 1)) (exact? (log 2)))",
            "(#f #f #f)",
        ),
        // A power that is a fraction is exact where the root is.
        (
            "(list (expt 4 1/2) (expt 8 2/3) (expt 4/9 3/2) (expt 8 -1/3) (expt 1 1/7) (expt 0 1/2) (expt 32 1/5))",
            "(2 4 8/27 1/2 1 0 2)",
        ),
        ("(expt 2 1/2)", "1.4142135623730951"),
        (
            "(list (expt -1 1/2) (expt -4 1/2) (expt -4 3/2) (expt -4.0 0.5))",
            "(+1.0i +2.0i -8.0i +2.0i)",
        ),
        ("(expt -4 -1/2)", "-0.5i"),
        ("(expt 2.0 0.5)", "1.4142135623730951"),
    ]);
}

#[test]
fn what_is_not_a_number_is_one_value_to_eqv_and_one_key() {
    check(&[
        (
            "(let ((a +nan.0) (b (/ 0. 0.)) (c (- +inf.0 +inf.0)) (d (sqrt -nan.0)))
               (list (eqv? a b) (eqv? a c) (eqv? b c) (eqv? a d) (equal? (list a) (list c)) (and (memv b (list 1 c)) #t)))",
            "(#t #t #t #t #t #t)",
        ),
        // It is still equal to no number, itself among them.
        ("(list (= +nan.0 +nan.0) (eqv? 0.0 -0.0) (eqv? +nan.0 0.0))", "(#f #f #f)"),
        (
            "(let ((table (make-hash-table)))
               (hash-table-set! table (/ 0. 0.) 'first)
               (hash-table-set! table (- +inf.0 +inf.0) 'second)
               (list (hash-table-count table) (hash-table-ref table +nan.0 #f)))",
            "(1 second)",
        ),
        (
            "(eqv? (make-rectangular +nan.0 1.0) (make-rectangular (- +inf.0 +inf.0) 1.0))",
            "#t",
        ),
    ]);
}

#[test]
fn long_fractions_are_in_lowest_terms_and_do_not_take_long() {
    check(&[
        // Consecutive Fibonacci numbers go through the most steps that a
        // greatest common divisor can take, each with the quotient 1.
        (
            "(define (fib n) (let loop ((a 0) (b 1) (n n)) (if (= n 0) a (loop b (+ a b) (- n 1)))))
             (list (gcd (fib 3000) (fib 3001)) (= (gcd (fib 3000) (fib 2000)) (fib 1000)))",
            "(1 #t)",
        ),
        (
            "(let* ((p (expt 3 5000)) (q (+ (expt 2 7000) 1)) (g (* 6 (expt 7 900))))
               (list (= (gcd (* p g) (* q g)) (* g (gcd p q)))
                     (= (gcd (- (* p g)) (* q g -1) 0) (* g (gcd p q)))
                     (= (gcd (* p g) g) g)
                     (gcd (expt 2 5000) (expt 3 4000))
                     (= (gcd (expt 2 5000) (expt 6 70)) (expt 2 70))))",
            "(#t #t #t 1 #t)",
        ),
        // Sums, differences, products and quotients of fractions whose
        // bottoms share a divisor, against the same worked out the long
        // way with integers.
        (
            "(let* ((g (expt 7 300)) (a (+ (expt 3 2000) 2)) (b (* g (+ (expt 2 3000) 1)))
                    (c (- (expt 5 1500) 4)) (d (* g (+ (expt 2 2900) 3)))
                    (x (/ a b)) (y (/ c d)))
               (define (same? z n m) (and (= (* (numerator z) m) (* (denominator z) n))
                                          (= 1 (gcd (numerator z) (denominator z)))
                                          (positive? (denominator z))))
               (list (same? (+ x y) (+ (* a d) (* c b)) (* b d))
                     (same? (- x y) (- (* a d) (* c b)) (* b d))
                     (same? (* x y) (* a c) (* b d))
                     (same? (/ x y) (* a d) (* b c))
                     (same? (/ x (- y)) (- (* a d)) (* b c))
                     (- x x) (/ x x) (+ x (- 1 x))))",
            "(#t #t #t #t #t 0 1 1)",
        ),
    ]);
    // A sum of two fractions of a hundred thousand bits each, which took
    // near half a second.
    let start = std::time::Instant::now();
    check(&[(
        "(let* ((x (/ (+ (expt 3 63000) 1) (+ (expt 2 100000) 1))) (y (/ (+ (expt 5 43000) 2) (+ (expt 2 99999) 3))))
           (integer? (+ x y)))",
        "#f",
    )]);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn what_is_raised_leaves_nothing_before_a_handler_has_dealt_with_it() {
    check(&[
        // A handler that returns lets the code go on inside dynamic-wind,
        // whose way out is taken once, at the end.
        (
            "(let ((log '()))
               (define (note x) (set! log (cons x log)))
               (let ((v (with-exception-handler
                         (lambda (e) (note 'handler) 10)
                         (lambda ()
                           (dynamic-wind (lambda () (note 'before))
                                         (lambda () (+ 1 (raise-continuable 'oops)))
                                         (lambda () (note 'after)))))))
                 (list v (reverse log))))",
            "(11 (before handler after))",
        ),
        // The handler runs where the error is: the parameter has the
        // value of that place, and the code goes on with it.
        (
            "(define p (make-parameter 1))
             (list (with-exception-handler
                    (lambda (e) (* 10 (p)))
                    (lambda () (parameterize ((p 2)) (+ (raise-continuable 'x) (p)))))
                   (p))",
            "(22 1)",
        ),
        (
            "(with-exception-handler (lambda (e) 42)
               (lambda () (call/cc (lambda (k) (+ 1 (raise-continuable 'x))))))",
            "43",
        ),
        (
            "(with-exception-handler (lambda (e) 1)
               (lambda () (+ (raise-continuable 'a) (raise-continuable 'b))))",
            "2",
        ),
        // A handler that leaves takes the way out of what is between.
        (
            "(let ((log '()))
               (list (call/cc
                      (lambda (k)
                        (with-exception-handler
                         (lambda (e) (k 'left))
                         (lambda ()
                           (dynamic-wind (lambda () #f)
                                         (lambda () (raise 'x))
                                         (lambda () (set! log (cons 'after log))))))))
                     log))",
            "(left (after))",
        ),
        // It may leave to a place inside the code that raised.
        (
            "(define inner #f)
             (with-exception-handler
              (lambda (e) (inner 5))
              (lambda () (+ 1 (call/cc (lambda (k) (set! inner k) (raise 'x))))))",
            "6",
        ),
        // One that returns from what cannot be continued: the error goes
        // on, and the way out is taken after the handler has run.
        (
            "(let ((log '()))
               (guard (e (#t (list e (reverse log))))
                 (with-exception-handler
                  (lambda (e) (set! log (cons 'handler log)))
                  (lambda ()
                    (dynamic-wind (lambda () #f)
                                  (lambda () (raise 'x))
                                  (lambda () (set! log (cons 'after log))))))))",
            "(x (handler after))",
        ),
        // The innermost way out first.
        (
            "(let ((log '()))
               (define (wind name thunk)
                 (dynamic-wind (lambda () (set! log (cons (list 'in name) log)))
                               thunk
                               (lambda () (set! log (cons (list 'out name) log)))))
               (guard (e (#t (list e (reverse log))))
                 (wind 'a (lambda () (wind 'b (lambda () (error \"no\")))))))",
            "(#<error \"no\"> ((in a) (in b) (out b) (out a)))",
        ),
        // An error of a handler's own code is for the handlers outside it.
        (
            "(with-exception-handler
              (lambda (e) (if (eq? e 'second) 100 0))
              (lambda ()
                (with-exception-handler
                 (lambda (e) (+ 1 (raise-continuable 'second)))
                 (lambda () (+ 1000 (raise-continuable 'first))))))",
            "1101",
        ),
        // What is raised on the way out takes the place of what was.
        (
            "(guard (e (#t e))
               (dynamic-wind (lambda () #f) (lambda () (raise 'a)) (lambda () (raise 'b))))",
            "b",
        ),
        // An escape is not an error for guard, and takes the way out.
        (
            "(let ((log '()))
               (list (call/cc
                      (lambda (k)
                        (guard (e (#t 'caught))
                          (dynamic-wind (lambda () #f)
                                        (lambda () (k 'escaped))
                                        (lambda () (set! log (cons 'after log)))))))
                     log))",
            "(escaped (after))",
        ),
        // Out of a coroutine, to who resumed it.
        (
            "(let* ((log '())
                    (c (make-coroutine
                        (lambda ()
                          (dynamic-wind (lambda () #f)
                                        (lambda () (yield 1) (error \"in there\"))
                                        (lambda () (set! log (cons 'after log))))))))
               (coroutine-resume c)
               (list (guard (e (#t 'caught)) (coroutine-resume c)) log))",
            "(caught (after))",
        ),
    ]);
    // And when nobody takes it at all.
    let mut vm = Vm::new();
    let result = run_in(
        &mut vm,
        "(define log '())
         (dynamic-wind (lambda () #f)
                       (lambda () (dynamic-wind (lambda () #f)
                                                (lambda () (error \"nobody\"))
                                                (lambda () (set! log (cons 'inner log)))))
                       (lambda () (set! log (cons 'outer log))))",
    );
    assert!(
        result.starts_with("error") && result.contains("nobody"),
        "{result}"
    );
    assert_eq!(run_in(&mut vm, "log"), "(outer inner)");
}

#[test]
fn names_read_without_regard_to_case_are_keywords_and_the_private_names_of_a_module_too() {
    check(&[
        (
            "#!fold-case
             (DEFINE (Frame #:KEY (Width 1)) WIDTH)
             (frame #:WIDTH 5)",
            "5",
        ),
        (
            "#!fold-case\n(list '#:Abc (keyword? '#:ABC) (eq? '#:abc '#:ABC))",
            "(#:abc #t #t)",
        ),
        ("(eq? '#:abc '#:ABC)", "#f"),
    ]);
    // The directive is before the module form: the names that the module
    // keeps to itself are found as they are read, folded.
    let mut vm = Vm::new();
    run_in(
        &mut vm,
        "#!fold-case
         (MODULE Loud (EXPORT Shout))
         (DEFINE (Quiet) 'quiet)
         (DEFINE (SHOUT) (QUIET))",
    );
    assert_eq!(
        run_in(&mut vm, "(list (shout) (loud:quiet))"),
        "(quiet quiet)"
    );
    assert!(run_in(&mut vm, "(quiet)").contains("unbound variable: quiet"));
}

#[test]
fn whole_division_of_floats_and_numbers_at_the_edges_of_the_floats() {
    check(&[
        // The quotient of two long floats, which would be one too many
        // if it were rounded before its whole part is taken.
        (
            "(call-with-values (lambda () (floor/ 18014398509481982. 3.)) list)",
            "(6004799503160660.0 2.0)",
        ),
        (
            "(floor-quotient 18014398509481984. 3.)",
            "6004799503160661.0",
        ),
        (
            "(list (floor-quotient -7. 2.) (floor-remainder -7. 2.) (truncate-quotient -7. 2.)
                   (truncate-remainder -7. 2.) (floor-quotient 7. -2.) (floor-remainder 7. -2.)
                   (quotient 7. 2) (modulo -7 2.))",
            "(-4.0 1.0 -3.0 -1.0 -4.0 -1.0 3.0 1.0)",
        ),
        // An infinite magnitude at an angle of nothing is real.
        (
            "(list (make-polar +inf.0 0.0) (make-polar 2 0.0) (make-polar -inf.0 0.0))",
            "(+inf.0 2.0 -inf.0)",
        ),
        // Powers and angles of exact numbers that no float holds.
        ("(expt (expt 10 400) 0.5)", "1.0e+200"),
        ("(< 9.99e99 (expt (expt 10 400) 0.25) 1.01e100)", "#t"),
        (
            "(< 0.99e-100 (expt (/ 1 (expt 10 400)) 0.25) 1.01e-100)",
            "#t",
        ),
        ("(expt (expt 10 400) 2.0)", "+inf.0"),
        (
            "(let ((huge (expt 10 400)))
               (list (atan huge huge) (atan (- huge) 1) (atan 1 (- huge)) (atan huge (* 2 huge))
                     (= (atan (- huge) (- huge)) (atan -1 -1))))",
            "(0.7853981633974483 -1.5707963267948966 3.141592653589793 0.4636476090008061 #t)",
        ),
        // The port that everybody reads from is not closed for all.
        (
            "(begin (close-port (current-input-port)) (close-input-port (current-input-port))
                    (list (eof-object? (read-char)) (input-port-open? (current-input-port))))",
            "(#t #t)",
        ),
        (
            "(let ((port (open-input-string \"abc\"))) (close-port port) (input-port-open? port))",
            "#f",
        ),
    ]);
}

#[test]
fn a_port_on_a_file_leaves_out_the_mark_of_its_encoding() {
    let path = std::env::temp_dir().join(format!("amacs-bom-{}.txt", std::process::id()));
    std::fs::write(&path, b"\xef\xbb\xbfhello\n").unwrap();
    let read = run(&format!(
        "(let ((port (open-input-file {path:?}))) (list (read-line port) (eof-object? (read-char port))))"
    ));
    // The bytes are the file's, mark and all.
    let bytes = run(&format!(
        "(bytevector-length (read-bytevector 100 (open-binary-input-file {path:?})))"
    ));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(read, "(\"hello\" #t)");
    assert_eq!(bytes, "9");
    check_errors(&[("(random 1e16)", "an exact integer, or a float")]);
}

#[test]
fn code_that_is_data_keeps_its_keywords() {
    assert_eq!(
        run("(define (f #:key (a 1)) a)
             (define-syntax m (syntax-rules () ((_ #:k v) (list 'k v)) ((_ v) (list 'plain v))))
             (list (eval '(f #:a 2)) (eval (read-from-string \"(f #:a 3)\"))
                   (eval '(begin (define (g #:optional (b 5) #:key (a 1)) (list a b)) (g 7 #:a 2)))
                   (eval '(m #:k 3)) (eval '(m 4)) (eval ''#:a) (eval '(vector '#:a)))"),
        "(2 3 (2 7) (k 3) (plain 4) #:a #(#:a))"
    );
}

#[test]
fn a_definition_takes_the_name_from_a_macro() {
    assert_eq!(
        run("(define-syntax m (syntax-rules () ((_) 1)))
             (define before (m))
             (define (m) 2)
             (list before (m) (procedure? m))"),
        "(1 2 #t)"
    );
    assert_eq!(
        run("(define-syntax a (syntax-rules () ((_) 1)))
             (define-values (a b) (values 3 4))
             (list a b)"),
        "(3 4)"
    );
}

#[test]
fn ellipses_within_ellipses_take_their_own_variables() {
    assert_eq!(
        run(
            "(define-syntax m (syntax-rules () ((_ (a ...) b ...) (list (list a b ...) ...))))
             (list (m (1 2) 3 4) (m (1 2) 3 4 5) (m () 3) (m (1)))"
        ),
        "(((1 3 4) (2 3 4)) ((1 3 4 5) (2 3 4 5)) () ((1)))"
    );
    assert_eq!(
        run("(define-syntax m (syntax-rules () ((_ (a b ...) ...) '((a ... b ...) ... (b ... ...)))))
             (m (1 2 3) (4 5) (6))"),
        "((1 4 6 2 3) (1 4 6 5) (1 4 6) (2 3 5))"
    );
    assert!(
        run("(define-syntax m (syntax-rules () ((_ a b ...) '((a b) ... ...)))) (m 1 2)")
            .contains("nothing before this ellipsis")
    );
}

#[test]
fn a_macro_that_a_macro_wrote_keeps_its_names_from_the_users() {
    assert_eq!(
        run("(define-syntax mk
               (syntax-rules ()
                 ((_ name e) (define-syntax name (syntax-rules () ((_) (let ((t 1)) (list t e))))))))
             (define t 'global)
             (mk inner t)
             (inner)"),
        "(1 global)"
    );
}

#[test]
fn let_values_binds_all_at_once_and_the_starred_one_in_turn() {
    assert_eq!(
        run("(let ((a 1))
               (list (let-values (((a) (values 2)) ((b) (values a))) (list a b))
                     (let*-values (((a) (values 2)) ((b) (values a))) (list a b))
                     (let-values (((x . rest) (values 1 2 3)) (all (values 4 5))) (list x rest all))))"),
        "((2 1) (2 2) (1 (2 3) (4 5)))"
    );
}

#[test]
fn forms_that_are_written_wrong_say_so() {
    for (form, message) in [
        ("(define (f a a) a)", "the parameter a is there twice"),
        ("(lambda (a b . a) a)", "the parameter a is there twice"),
        ("(define (g #:key a a) a)", "this parameter is there twice"),
        (
            "(let () (define a 1) (define-values (p q) (values 1 2)))",
            "a body must end with an expression",
        ),
        (
            "(case 1 (else 'a) ((1) 'b))",
            "the else clause of a case is its last",
        ),
        ("(define x 1 2)", "a variable is defined with one value"),
        (
            "(define-record-type node (make-node node) node? (node node-value))",
            "a field cannot have the name of its record type",
        ),
        (
            "(define-record-type q (make-q a nosuch) q? (a q-a))",
            "no field of the record type",
        ),
        (
            "(define-record-type q (make-q a) q? (a q-a) (a q-b))",
            "this field is there twice",
        ),
        (
            "(define-record-type q (make-q a) 5 (a q-a))",
            "the predicate of a record type is a name",
        ),
        (
            "(define l '(1)) `,@l",
            "it cannot stand alone or after a dot",
        ),
        (
            "(define l '(1)) `(x . ,@l)",
            "it cannot stand alone or after a dot",
        ),
    ] {
        let result = run(form);
        assert!(result.contains(message), "{form}: {result}");
    }
    assert_eq!(
        run("(define-record-type q (make-q a) #f (a q-a)) (q-a (make-q 3))"),
        "3"
    );
}

#[test]
fn unquotes_after_a_dot_at_every_depth() {
    assert_eq!(
        run("(define x 5) (define (f . args) (cons 'f args)) (define l '(1 2))
             (list `(1 . ,x) `(1 2 . ,l) `(1 `(2 . ,(f ,x))) `(a . `(b ,(c ,x))) `(1 `(2 ,(f . ,l))))"),
        "((1 . 5) (1 2 1 2) (1 `(2 unquote (f 5))) (a quasiquote (b ,(c 5))) (1 `(2 ,(f 1 2))))"
    );
}

#[test]
fn many_uses_of_macros_in_a_file_are_not_an_endless_expansion() {
    assert_eq!(
        run("(define-syntax id (syntax-rules () ((_ x) x)))
             (eval (list 'let '() (cons 'begin (make-list 20000 '(id 1))) ''done))"),
        "done"
    );
    assert!(
        run("(define-syntax loop (syntax-rules () ((_) (loop)))) (loop)")
            .contains("does not come to an end")
    );
    assert!(
        run("(define-syntax grow (syntax-rules () ((_) (list (grow))))) (grow)")
            .contains("nested too deeply")
    );
}

#[test]
fn a_default_that_a_macro_wrote_is_not_shown_as_the_use_of_the_macro() {
    let shown = run("(define-syntax defk
                       (syntax-rules () ((_ n) (define (n x #:key (scale 2)) (* x scale)))))
                     (defk f)
                     (define (g x #:key (scale 2)) x)
                     (list (f 2) (describe 'f) (describe 'g))");
    assert!(!shown.contains("defk f"), "{shown}");
    assert!(shown.contains("(g x #:key (scale 2))"), "{shown}");
}

#[test]
fn lists_that_are_none_are_errors_to_what_goes_through_them() {
    for (form, message) in [
        ("(map (lambda (x) x) \"abc\")", "map: expected a list"),
        ("(map (lambda (x) x) 5)", "map: expected a list"),
        ("(map (lambda (x) x) '(1 2 . 3))", "map: expected a list"),
        (
            "(for-each display (vector 1 2))",
            "for-each: expected a list",
        ),
        ("(reverse! (list 1 2 'x . (3)))", ""),
        ("(reverse! 5)", "reverse!: expected a list"),
        (
            "(reverse! (cons 1 (cons 2 3)))",
            "reverse!: expected a list",
        ),
        (
            "(append-reverse! (cons 1 2) '())",
            "append-reverse!: expected a list",
        ),
    ] {
        let result = run(form);
        if message.is_empty() {
            assert_eq!(result, "(3 x 2 1)", "{form}");
        } else {
            assert!(result.contains(message), "{form}: {result}");
        }
    }
    assert_eq!(
        run(
            "(list (map + '(1 2) '(10 20 30)) (map car '()) (reverse! '()) (append-reverse! (list 2 1) '(3)))"
        ),
        "((11 22) () () (1 2 3))"
    );
}

#[test]
fn chars_and_text_at_their_edges() {
    assert_eq!(
        run(
            "(list (char-upcase #\\ß) (char-upcase #\\a) (string-map char-upcase \"aßc\")
                   (char-numeric? #\\5) (char-numeric? #\\½) (char-numeric? #\\٣)
                   (string-search \"abc\" \"\" 3) (string-search \"abc\" \"c\" 1))"
        ),
        "(#\\ß #\\A \"AßC\" #t #f #t 3 2)"
    );
    assert!(run("(string-search \"abc\" \"\" 10)").contains("past the end"));
    assert!(run("\"\\x+41;\"").contains("a char escape is written"));
    assert!(run("#\\x+41").starts_with("error:"));
    assert_eq!(run("(list \"\\x41;\" #\\x41)"), "(\"A\" #\\A)");
    // A line of a string that goes on, in a file with the line ends of
    // Windows.
    assert_eq!(run("\"a\\\r\n   b\""), "\"ab\"");
}

#[test]
fn the_reader_says_what_is_missing() {
    assert!(run("'(a .)").contains("nothing follows the dot"));
    assert!(run("'(a . )").contains("nothing follows the dot"));
    assert!(run("'(1 #;)").contains("nothing follows #;"));
    assert_eq!(run("'(1 #;2 3 . 4)"), "(1 3 . 4)");
    // What cannot be read from a string is an error of reading, with
    // its place, counted from one as everywhere.
    assert_eq!(
        run("(guard (e ((read-error? e) (error-object-message e)))
               (read-from-string \"\n     ) 2\"))"),
        "\"read-from-string: this closes a bracket that was never opened, at line 2, column 6 of the string\""
    );
    assert!(run("(read (open-input-string \"\n       ) x\"))").contains("at line 2, column 8"));
}

#[test]
fn the_keys_of_a_json_object_stay_in_their_order() {
    assert_eq!(
        run(
            "(list (json-decode \"{\\\"b\\\":1,\\\"a\\\":2,\\\"c\\\":{\\\"z\\\":1,\\\"y\\\":2}}\")
                   (json-encode (json-decode \"{\\\"b\\\":1,\\\"a\\\":2}\")))"
        ),
        "(((b . 1) (a . 2) (c (z . 1) (y . 2))) \"{\\\"b\\\":1,\\\"a\\\":2}\")"
    );
}

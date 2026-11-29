;;; fib.scm: the same sum in the Scheme of amacs, and how long it takes.
(define (fib n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))
(define (now) (string->number (format-current-time "%s.%f")))
(define (fib-time) (let ((start (now))) (fib 30) (- (now) start)))

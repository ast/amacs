;;; fib.el --- the same sum in Emacs Lisp  -*- lexical-binding: t -*-
(defun fib (n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))
(defun fib-interpreted-time () (car (benchmark-run 1 (fib 30))))

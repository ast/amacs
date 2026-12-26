;;; The secrets of agenix, edited as any encrypted file: a file named
;;; secrets.nix says who each .age file beside it or under it is for, and
;;; that is who such a file is written for when it is saved. C-x C-f on
;;; the secret and C-x C-s do what `agenix -e` does, and the plain text is
;;; never in a file. runtime/lib/crypt-file.scm asks here.

(define-option 'agenix-rules-file "secrets.nix"
  "The name of the file with the rules of agenix: who each secret is for.
It is looked for in the directory of a secret and in those above it. #f
leaves the rules of agenix unread.")

(define-option 'agenix-nix-program "nix-instantiate"
  "The program that evaluates the rules of agenix, as agenix itself does.")

;; A text as Nix writes a string.
(define (%agenix-string text)
  (string-append
   "\""
   (string-replace (string-replace (string-replace text "\\" "\\\\") "\"" "\\\"")
                   "$" "\\$")
   "\""))

(define (agenix-recipients file)
  "Who the rules of agenix say that a secret is for: the public keys of
its rule in the nearest secrets.nix at or above its directory, where the
rule is named by the file's name from there, as secrets/password.age. #f
if there are no rules there or none for the file. An error if the rules
cannot be evaluated, with what Nix said."
  (let* ((file (expand-file-name file))
         (rules-name (option 'agenix-rules-file))
         (rules (and rules-name (file-above (file-name-directory file) rules-name))))
    (and rules
         (let* ((directory (file-name-directory rules))
                (name (substring file (+ (string-length directory) 1)
                                 (string-length file)))
                (result
                 (run-process-in
                  'local (option 'agenix-nix-program)
                  (list "--json" "--eval" "--strict" "--expr"
                        (string-append
                         "let rules = import (/. + " (%agenix-string rules) ");"
                         " name = " (%agenix-string name) ";"
                         " in if rules ? ${name} then rules.${name}.publicKeys else null")))))
           (unless (eqv? (car result) 0)
             (error (string-append
                     (file-name-nondirectory rules) ": "
                     (let ((lines (filter (lambda (line) (not (string-null? line)))
                                          (string-split (caddr result) #\newline))))
                       (cond
                        [(pair? lines) (car lines)]
                        [(car result) "the rules could not be evaluated"]
                        [else (string-append (option 'agenix-nix-program)
                                             " could not be run")])))))
           (let ((keys (json-decode (cadr result))))
             (and (vector? keys)
                  (> (vector-length keys) 0)
                  (vector->list keys)))))))

(define-crypt-recipient-finder 'agenix
  (lambda (file backend)
    (and (eq? backend 'age) (agenix-recipients file))))

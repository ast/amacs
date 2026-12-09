;;; Asking the user for things. Each of these waits for the answer with
;;; `await`, so the editor goes on working while the question is open.

(define (message . parts)
  "Shows the parts, joined, in the echo area. A part that is not a string
is shown as `display` would show it."
  (%message (apply string-append (map value->string parts))))

(define (read-string prompt #:optional (initial #f))
  "Reads a line in the minibuffer and returns it. The optional argument is
the text the line starts with. With a number in the place of the prompt it
is the procedure of any Scheme: that many chars of a port, which is the
optional argument, or of the current input port."
  (cond [(not (integer? prompt))
         (await (%read-string prompt (or initial "") 'none))]
        [initial (%port-read-string prompt initial)]
        [else (%port-read-string prompt)]))

(define (read-passwd prompt)
  "Reads a secret, such as a password, in the minibuffer and returns it.
What is typed is shown as stars. It is not kept in a history, and no hook
sees it."
  (await (%read-secret prompt)))

(define (read-file-name prompt #:optional (initial (string-append (working-directory) "/")))
  "Reads a file name, with completion. The input starts as the optional
argument, or else as the working directory. As in Emacs, // and /~ in what
is typed start the name anew, and what is before them is not returned."
  (%typed-file-name
   (await (%read-string prompt
                        initial
                        'file))))

;; What the open prompt for a directory suggests: the input that it
;; started with and the suggestions, or #f.
(define %prompt-suggestions #f)

(define (%prompt-suggested-offers kind input)
  "The arguments after the input for set-prompt-offers!, if the open
prompt is one of read-directory-name that was given suggestions and its
input is still what it started with; else #f."
  (and %prompt-suggestions
       (equal? kind "directory")
       (equal? input (car %prompt-suggestions))
       (list "suggestions" ""
             (map (lambda (suggestion)
                    (list (car suggestion)
                          (if (null? (cdr suggestion)) "" (cadr suggestion))
                          #f
                          (car suggestion)))
                  (cdr %prompt-suggestions))
             #f)))

(define (read-directory-name prompt #:optional initial (suggestions '()))
  "Reads where to put something: the name of a directory, or a new name in
one. Directories are offered as completions; RET takes a name that ends in
a slash as it stands, and otherwise completes it. As in Emacs, // and /~
in what is typed start the name anew.

The input starts as the optional second argument, or else as the working
directory. The optional third argument is a list of suggestions, each a
list of a directory and a few words about it: they are listed before the
entries of the directory for as long as the input is untouched, and RET on
one that was chosen takes it."
  (let ((initial (or initial (string-append (working-directory) "/")))
        (before %prompt-suggestions))
    (dynamic-wind
      (lambda ()
        (set! %prompt-suggestions (and (pair? suggestions) (cons initial suggestions))))
      (lambda ()
        (%typed-file-name (await (%read-string prompt initial 'directory))))
      (lambda () (set! %prompt-suggestions before)))))

(define (read-buffer-name prompt)
  "Reads a buffer name, with completion."
  (await (%read-string prompt "" 'buffer)))

(define (completing-read prompt candidates #:optional (category 'choice))
  "Lets the user choose one of the candidates, narrowing them by typing,
and returns the choice as a string. A candidate is a string, or a list of a
string and an annotation shown beside it. If nothing matches, the text
typed is returned. The optional category names the kind of thing, which
keeps a separate input history for it."
  (await (%completing-read prompt candidates category)))

(define (y-or-n? prompt)
  "Asks a yes-or-no question and returns #t or #f."
  (await (%y-or-n prompt)))

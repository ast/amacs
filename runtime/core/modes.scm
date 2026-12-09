;;; Major and minor modes.
;;;
;;; A mode has a keymap of the same name, so `(define-key 'rust-mode ...)`
;;; binds a key in buffers that are in rust-mode or a mode derived from it.

(define (%mode-hook-name mode)
  (string->symbol (string-append (symbol->string mode) "-hook")))

;; Runs the hooks of MODE's ancestors, oldest first, and then its own.
(define (%run-mode-hooks mode)
  (let ((parent (%mode-parent mode)))
    (when parent (%run-mode-hooks parent))
    (run-hooks (%mode-hook-name mode))))

;; Whether a mode is another one or is derived from it.
(define (%mode-derived? mode ancestor)
  (and mode
       (or (eq? mode ancestor)
           (%mode-derived? (%mode-parent mode) ancestor))))

;; Gives the current buffer a major mode. A buffer that leaves the modes
;; of special-mode, which made it read-only, can be typed into again.
(define (%enter-major-mode! mode)
  (when (and (%mode-derived? (major-mode) 'special-mode)
             (not (%mode-derived? mode 'special-mode)))
    (set-buffer-read-only! #f))
  (%set-major-mode! mode)
  ;; The options that the buffer had for itself are gone with the old
  ;; mode. A minor mode that is still on and gave the buffer one, as
  ;; writing-mode gives its column, gives it again here.
  (run-hooks 'change-major-mode-hook))

;; Defines a major mode and the command that selects it:
;;
;;   (define-major-mode rust-mode prog-mode "Rust"
;;     "Major mode for Rust source."
;;     (set-local! 'tab-width 4))
;;
;; The parent is another mode, or #f. The body runs each time the mode is
;; selected, before the mode hooks.
(set-documentation! 'define-major-mode
  "(define-major-mode name parent \"Pretty name\" \"Documentation.\" body ...)
Defines a major mode and the command that selects it. The parent is another
mode, or #f. The body runs each time the mode is selected, before the hooks
of the mode and its ancestors.")

(define-syntax define-major-mode
  (syntax-rules ()
    [(_ name parent pretty doc body ...)
     (begin
       (%define-mode 'name 'parent pretty)
       (define-command (name)
         doc
         (%enter-major-mode! 'name)
         body ...
         (%run-mode-hooks 'name)))]))

;; Turns a minor mode on or off without saying so, for use in hooks and
;; init files. A mode defined as global is switched everywhere.
(define %global-modes '())

(define (%switch-mode! mode on)
  (unless (equal? on (minor-mode-enabled? mode))
    (%set-minor-mode! mode (if (member mode %global-modes) #t #f) on)
    (run-hooks (%mode-hook-name mode))))

(define (enable-mode! mode)
  "Turns a minor mode on without saying so, for hooks and init files. A
mode defined as global is turned on everywhere."
  (%switch-mode! mode #t))

(define (disable-mode! mode)
  "Turns a minor mode off without saying so."
  (%switch-mode! mode #f))

(define (%toggle-minor-mode name pretty global?)
  (let ((on (not (minor-mode-enabled? name))))
    (%set-minor-mode! name global? on)
    (run-hooks (%mode-hook-name name))
    (message pretty (if on " mode enabled" " mode disabled"))))

;; Defines a minor mode and the command that toggles it in the current buffer:
;;
;;   (define-minor-mode ruler-mode "Ruler" "Show a ruler.")
;;
;; The mode's hook runs on every toggle; use `minor-mode-enabled?` in it.
(set-documentation! 'define-minor-mode
  "(define-minor-mode name \"Pretty name\" \"Documentation.\")
Defines a minor mode and the command that toggles it in the current buffer.
The mode's hook runs on every toggle; use `minor-mode-enabled?` in it.")

(set-documentation! 'define-global-minor-mode
  "(define-global-minor-mode name \"Pretty name\" \"Documentation.\")
Like `define-minor-mode`, for a mode that is on in every buffer at once.")

(define-syntax define-minor-mode
  (syntax-rules ()
    [(_ name pretty doc)
     (begin
       (%define-mode 'name #f pretty)
       (define-command (name) doc (%toggle-minor-mode 'name pretty #f)))]))

;; Like `define-minor-mode`, for a mode that is on in every buffer at once.
(define-syntax define-global-minor-mode
  (syntax-rules ()
    [(_ name pretty doc)
     (begin
       (%define-mode 'name #f pretty)
       (set! %global-modes (cons 'name %global-modes))
       (define-command (name) doc (%toggle-minor-mode 'name pretty #t)))]))

;;; What a library knows of each mode
;;;
;;; A library that serves several modes, such as the one for links, keeps a
;;; hash table from the name of a mode to what that mode told it, often a
;;; list of keys and values.

(define (mode-lookup table)
  "The entry of a hash table for the major mode of the current buffer, or
for the nearest of the modes that it is derived from that has one; #f if
none has. The keys of the table are names of modes."
  (let loop ((mode (major-mode)))
    (and mode
         (or (hash-table-ref table mode)
             (loop (%mode-parent mode))))))

(define (property-ref properties key #:optional default)
  "The value after a key in a list of keys and values, such as
'(marker \"#\" max-level 6); the default, or else #f, if the key is not
there."
  (cond [(or (null? properties) (null? (cdr properties)))
         default]
        [(eq? (car properties) key) (cadr properties)]
        [else (property-ref (cddr properties) key default)]))

;;; Choosing a major mode for a file
;;;
;;; What decides, in order: the procedures of `add-auto-mode-function!`,
;;; the whole name of the file, the end of its name, and the program that
;;; its first line says runs it.

;; Pairs of (pattern . mode), newest first. A pattern that starts with a
;; dot is the end of a name, any other a whole name.
(define %auto-modes '())

;; Pairs of (program . mode), newest first.
(define %interpreter-modes '())

;; Procedures of a file name and a first line, newest first.
(define %auto-mode-functions '())

(define (add-auto-mode! pattern mode)
  "Files named by the pattern open in the mode. A pattern that starts with
a dot, such as \".rs\", stands for the names that end in it; any other,
such as \"Makefile\", for that name alone, in any directory. A whole name
decides before an ending does, and of two patterns that fit, the one added
last."
  (let ((pattern (if (string-prefix? "/" pattern)
                     (substring pattern 1 (string-length pattern))
                     pattern)))
    (set! %auto-modes (cons (cons pattern mode) %auto-modes))))

(define (add-interpreter-mode! program mode)
  "Files whose first line says that the program runs them, as
\"#!/usr/bin/env bash\" says of bash, open in the mode, if their names ask
for none. The program is named without its directory and without a
version: \"python\" stands for python3 and python3.12 too."
  (set! %interpreter-modes (cons (cons program mode) %interpreter-modes)))

(define (add-auto-mode-function! procedure)
  "Ask the procedure which mode a file opens in, before the name of the
file is looked at. It is called with the name of the file and the first
line of its text, and returns the name of a mode, or #f to leave the
choice to others. For what a pattern cannot say: a mode for the files of a
directory, or one that depends on the text."
  (set! %auto-mode-functions (cons procedure %auto-mode-functions)))

(define (interpreter-of line)
  "The program that a first line such as \"#!/usr/bin/env python3\" says
runs the file, without its directory and its version: \"python\". #f if
the line says none."
  (let* ((found (regexp-search
                 "^#![ \t]*(?:\\S*/)?env(?:[ \t]+(?:-\\S+|\\w+=\\S*))*[ \t]+(\\S+)|^#![ \t]*(\\S+)"
                 line))
         (span (and found (or (cadr found) (caddr found)))))
    (and span
         (let ((name (file-name-nondirectory
                      (substring line (car span) (cadr span)))))
           (car (regexp-replace "[0-9.]+$" name ""))))))

(define (%auto-mode-by-name file)
  (let ((base (file-name-nondirectory file)))
    (define (first-fitting fits?)
      (let loop ((entries %auto-modes))
        (cond [(null? entries) #f]
              [(fits? (car (car entries))) (cdr (car entries))]
              [else (loop (cdr entries))])))
    (or (first-fitting (lambda (pattern) (string=? pattern base)))
        (first-fitting (lambda (pattern)
                         (and (string-prefix? "." pattern)
                              (string-suffix? pattern base)))))))

(define (auto-mode file #:optional (line ""))
  "The mode that a file opens in, or #f if nothing says: the name of the
file and, if given, the first line of its text. `add-auto-mode!`,
`add-interpreter-mode!` and `add-auto-mode-function!` say which."
  (or (let loop ((procedures %auto-mode-functions))
        (and (pair? procedures)
             (or ((car procedures) file line)
                 (loop (cdr procedures)))))
      (%auto-mode-by-name file)
      (let* ((program (interpreter-of line))
             (entry (and program (assoc program %interpreter-modes))))
        (and entry (cdr entry)))))

(define (%buffer-first-line)
  (buffer-substring (point-min) (line-end-position (point-min))))

(add-hook! 'find-file-hook
           (lambda ()
             (let* ((file (buffer-file-name))
                    (mode (and file (auto-mode file (%buffer-first-line)))))
               (when mode (call-command mode)))))

;;; Built-in modes

(define-command (fundamental-mode)
  "Major mode with no special behaviour."
  (%enter-major-mode! 'fundamental-mode)
  (%run-mode-hooks 'fundamental-mode))

(define-major-mode text-mode #f "Text"
  "Major mode for text written for people to read.")

(define-major-mode prog-mode #f "Prog"
  "Parent of the major modes for programming languages.")

(define-major-mode conf-mode #f "Conf"
  "Parent of the major modes for configuration files.")

(define-major-mode special-mode #f "Special"
  "Parent of the major modes of buffers that are not typed into, such as
lists that the editor makes, where a key alone runs a command. The buffer
is read-only: code writes it with %replace-buffer-text!. ? and h show what
the keys of the mode do.")

(define (%special-mode-read-only)
  ;; The body of a mode does not run for the modes that come from it, and
  ;; its hook does: thus this is a hook.
  (set-buffer-read-only! #t))

(add-hook! 'special-mode-hook %special-mode-read-only)

(define-key 'special-mode "?" 'describe-mode)
(define-key 'special-mode "h" 'describe-mode)

(add-auto-mode! ".txt" 'text-mode)

;;; Built-in minor modes. Their behaviour is part of the editor; these
;;; define the commands that switch them.

(define-minor-mode paredit-mode "Paredit"
  "Keep brackets balanced while editing Lisp code.")

(define-global-minor-mode auto-pair-mode ""
  "Insert brackets and quotes in pairs.")

(define-minor-mode hl-line-mode ""
  "Mark the line that point is on.")

(define-minor-mode symbol-highlight-mode ""
  "Mark the other occurrences of the symbol at point.")

(define-global-minor-mode show-paren-mode ""
  "Mark the bracket at point and the one that it is paired with: the
closing bracket before point with the one that opens it, or else the
opening bracket at point with the one that closes it, in the face
show-paren-match. A bracket that has no partner, or one of another shape as
( with ], is marked in the face show-paren-mismatch. Brackets in strings
and comments are text and are not marked. Where the bracket that opens
is above what the window shows, the echo area says its line. On from the
start;
(disable-mode! 'show-paren-mode) turns it off.")

(enable-mode! 'show-paren-mode)

(define-minor-mode rainbow-delimiters-mode ""
  "Draw each round, square and curly bracket in the colour of how deep it
is: a bracket that no other is around in the first colour, the brackets in
it in the second, and so on through nine colours and then from the first
again. The two brackets of a pair have one colour. Brackets in strings and
comments are text. The faces are rainbow-delimiters-depth-1 to
rainbow-delimiters-depth-9. For code: turn it on in a hook, as in
(add-hook! 'prog-mode-hook (lambda () (enable-mode! 'rainbow-delimiters-mode))).")

(define-minor-mode hl-todo-mode ""
  "Make words such as TODO and FIXME stand out in comments.")

(define-minor-mode whitespace-mode ""
  "Mark trailing whitespace and text beyond `whitespace-line-column`.")

(define-minor-mode hide-markup-mode ""
  "Leave markup out of what is shown, so that text reads as it is meant:
the marks around emphasis, as the stars of *strong*, and of a link all but
its text. The line that point is on is shown as it is written, markup and
all, so that what is edited is seen. Only how the text is shown changes,
not the text. For Org and Markdown: turn it on in a hook, as in
(add-hook! 'org-mode-hook (lambda () (enable-mode! 'hide-markup-mode))).")

(define-minor-mode org-indent-mode ""
  "Show the text of a file of Org indented under its headings: a heading
is moved in by a column for each level above its own, and the text under
it starts where the text of the heading starts, which the option
`org-indent-step` moves. Only how the text is shown
changes: the lines of the file start where they did. For Org: turn it on
in a hook, as in
(add-hook! 'org-mode-hook (lambda () (enable-mode! 'org-indent-mode))).")

(define-minor-mode visual-line-mode ""
  "Break lines that are too long for the window between words, where they
are otherwise broken at the edge of the window with a mark. Only how the
text is shown changes, not the text. For prose: turn it on in a hook, as
in (add-hook! 'markdown-mode-hook (lambda () (enable-mode! 'visual-line-mode))).")

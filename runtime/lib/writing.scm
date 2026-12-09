;;; Writing: a mode for prose, as Olivetti is in Emacs. The text is a
;;; column in the middle of the window, as wide as the option
;;; writing-width, with the lines broken between words and an empty margin
;;; on each side. Only how the text is shown changes, not the text.
;;;
;;;   (add-hook! 'markdown-mode-hook (lambda () (enable-mode! 'writing-mode)))
;;;   (set-option! 'writing-width 72)
;;;
;;; Two things are off until the options say so:
;;;
;;;   writing-typewriter     point stays in the middle row of the window
;;;   writing-prose-helpers  the mode line says how many words there are,
;;;                          " and -- are typed as curly quotes and dashes,
;;;                          and the spelling of the text is checked
;;;
;;; The column is made by the editor (the option writing-width is declared
;;; there); what is here is the mode, and what goes with it.

(define-option 'writing-typewriter #f
  "Whether writing-mode keeps point in the middle row of the window, so
that the text moves up as you write and your eyes stay still.")

(define-option 'writing-prose-helpers #f
  "Whether writing-mode shows the number of words in the mode line, types
curly quotes and dashes, and checks spelling.")

(define-minor-mode writing-mode "Writing"
  "Show the text as a column in the middle of the window, as wide as the
option `writing-width`, with the lines broken between words. Line numbers
are not shown. Only how the text is shown changes, not the text. The
options `writing-typewriter` and `writing-prose-helpers` add to it.")

;;; Words

(define (writing-word-count)
  "The number of words in the current buffer."
  (length (filter (lambda (word) (not (equal? word "")))
                  (string-split (buffer-substring (point-min) (point-max))))))

;; The tick that the count of a buffer was made at, and the count.
(define %writing-counts (make-hash-table))

(define (%writing-show-count)
  (let* ((name (buffer-name))
         (tick (buffer-tick))
         (known (hash-table-ref %writing-counts name #f)))
    (unless (and known (= (car known) tick))
      (hash-table-set! %writing-counts name
                       (cons tick (writing-word-count))))
    (let ((count (cdr (hash-table-ref %writing-counts name #f))))
      (set-mode-line-text! (string-append (number->string count)
                                          (if (= count 1) " word" " words"))))))

;;; Curly quotes and dashes
;;;
;;; The keys " ' and - are bound in the mode, so that a quote is curled when
;;; it is typed, and not afterwards. With the option off they insert what
;;; they say.

(define (%writing-opens? before)
  ;; A quote opens after nothing, a space or an opening bracket.
  (or (not before)
      (member before '(" " "\n" "\t" "(" "[" "{" "—" "“" "‘"))))

(define (%writing-before)
  ;; The char before point, or #f at the start.
  (and (> (point) (point-min)) (char-after (- (point) 1))))

(define-command (writing-double-quote)
  "Insert a curly double quote, or a straight one if
`writing-prose-helpers` is off."
  (if (option 'writing-prose-helpers)
      (insert (if (%writing-opens? (%writing-before)) "“" "”"))
      (call-command 'self-insert-command)))

(define-command (writing-single-quote)
  "Insert a curly single quote or apostrophe, or a straight one if
`writing-prose-helpers` is off."
  (if (option 'writing-prose-helpers)
      (insert (if (%writing-opens? (%writing-before)) "‘" "’"))
      (call-command 'self-insert-command)))

(define-command (writing-hyphen)
  "Insert a hyphen. A second one in a row makes an em dash, if
`writing-prose-helpers` is on."
  (if (and (option 'writing-prose-helpers) (equal? (%writing-before) "-"))
      (begin (delete-region (- (point) 1) (point))
             (insert "—"))
      (call-command 'self-insert-command)))

(define-key 'writing-mode "\"" 'writing-double-quote)
(define-key 'writing-mode "'" 'writing-single-quote)
(define-key 'writing-mode "-" 'writing-hyphen)

;;; After each command

(define (%writing-after-command)
  (when (minor-mode-enabled? 'writing-mode)
    (when (option 'writing-typewriter)
      (call-command 'recenter-top-bottom))
    (when (option 'writing-prose-helpers)
      (%writing-show-count))))

(add-hook! 'post-command-hook %writing-after-command)

(define (%writing-toggled)
  (if (minor-mode-enabled? 'writing-mode)
      (when (option 'writing-prose-helpers)
        (spell-in-text))
      (set-mode-line-text! #f)))

(add-hook! 'writing-mode-hook %writing-toggled)

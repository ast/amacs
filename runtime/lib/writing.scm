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
;;;   writing-prose-helpers  writing-helpers-mode is on with the mode
;;;
;;; writing-helpers-mode is a mode of its own, which can be on without the
;;; column: the mode line says how many words there are, " ' and -- are
;;; typed as curly quotes and dashes, and the spelling of the text is
;;; checked. Unlike the column, it changes what is typed.
;;;
;;; The column itself is the editor's: the option body-width, which the
;;; mode gives its buffer. Any mode can do the same.

(module writing (export writing-word-count))

(define-option 'writing-width 66
  "How many columns wide the text of writing-mode is, from 1 to 10000. The
mode reads it when it is turned on.")

(define-option 'writing-typewriter #f
  "Whether writing-mode keeps point in the middle row of the window, so
that the text moves up as you write and your eyes stay still.")

(define-option 'writing-prose-helpers #f
  "Whether writing-mode turns writing-helpers-mode on with it: the number
of words in the mode line, curly quotes and dashes as they are typed, and
the spelling checked.")

(define-minor-mode writing-mode "Writing"
  "Show the text as a column in the middle of the window, as wide as the
option `writing-width`, with the lines broken between words. Line numbers
are not shown. Only how the text is shown changes, not the text. The
options `writing-typewriter` and `writing-prose-helpers` add to it.")

(define-minor-mode writing-helpers-mode "Prose"
  "Help with prose as it is typed: the mode line says how many words the
buffer has, `\"` and `'` are typed as curly quotes, a second `-` makes an
em dash, and the spelling is checked. `C-q` before one of these keys types
what the key says. `writing-mode` turns it on with itself if the option
`writing-prose-helpers` is set.")

;;; What is remembered of a buffer, by its name

(define-record-type writing-state
  (%make-writing-state place tick shown timer helpers spell)
  %writing-state?
  ;; The window that was selected after the last command, where point was
  ;; in it and where it started, for the typewriter.
  (place %writing-place %writing-set-place!)
  ;; The tick that the words were last counted and shown at.
  (tick %writing-tick %writing-set-tick!)
  ;; What the mode line was last given to show, to know it as ours.
  (shown %writing-shown %writing-set-shown!)
  ;; The timer that will count the words, while one is set.
  (timer %writing-timer %writing-set-timer!)
  ;; Whether writing-mode turned the helpers on, and the helpers the
  ;; spelling, and nobody has turned them off since: each turns off what
  ;; it turned on and what is still as it left it.
  (helpers %writing-helpers %writing-set-helpers!)
  (spell %writing-spell %writing-set-spell!))

(define %writing-buffers (make-hash-table))

(define (%writing-state)
  (let ((name (buffer-name)))
    (or (hash-table-ref %writing-buffers name #f)
        (let ((state (%make-writing-state #f #f #f #f #f #f)))
          (hash-table-set! %writing-buffers name state)
          state))))

(add-hook! 'kill-buffer-hook
  (lambda (name)
    (let ((state (hash-table-ref %writing-buffers name #f)))
      (when (and state (%writing-timer state))
        (cancel-timer! (%writing-timer state))))
    (hash-table-delete! %writing-buffers name)))
(add-hook! 'rename-buffer-hook
  (lambda (old new) (move-buffer-key! %writing-buffers old new)))

;;; Words
;;;
;;; The words are counted when the text has been left alone for a moment,
;;; not after every key: counting reads the whole buffer.

(define %writing-count-delay 300)

(define (writing-word-count)
  "The number of words in the current buffer."
  (word-count))

;; Shows text in the mode line, if the mode line has nothing to say that
;; other code put there: the place is one that modes share. Returns
;; whether it was shown.
(define (%writing-show! text)
  (let ((state (%writing-state)))
    (and (or (not (mode-line-text))
             (equal? (mode-line-text) (%writing-shown state)))
         (begin (set-mode-line-text! text)
                (%writing-set-shown! state text)
                #t))))

;; Counts the words and shows the count. The words are taken as counted
;; only if the count could be shown: else it is tried again after the
;; next command.
(define (%writing-show-count!)
  (let* ((state (%writing-state))
         (count (word-count)))
    (when (%writing-show! (string-append (number->string count)
                                         (if (= count 1) " word" " words")))
      (%writing-set-tick! state (buffer-tick)))))

;; Counts the words of the current buffer when it has been left alone for
;; a moment. The timer is the buffer's own, and counts in that buffer
;; whichever buffer is the current one when its time has come.
(define (%writing-count-later)
  (let ((state (%writing-state))
        (name (buffer-name)))
    (unless (equal? (%writing-tick state) (buffer-tick))
      (when (%writing-timer state) (cancel-timer! (%writing-timer state)))
      (%writing-set-timer!
       state
       (run-after %writing-count-delay
         (lambda ()
           ;; The buffer may have another name by now, or be gone.
           (let ((state (hash-table-ref %writing-buffers name #f)))
             (when state
               (%writing-set-timer! state #f)
               (with-current-buffer name
                 (when (minor-mode-enabled? 'writing-helpers-mode)
                   (%writing-show-count!)))))))))))

;;; Curly quotes and dashes
;;;
;;; The keys " ' and - are those of writing-helpers-mode, so that a quote
;;; is curled when it is typed, and not afterwards. With a prefix argument
;;; they insert what they say, that many times.

;; Whether a quote typed here opens: after nothing, a space or an opening
;; bracket.
(define (%writing-opens? before)
  (or (not before)
      (member before '(" " "\n" "\t" "(" "[" "{" "—" "“" "‘"))))

;; The char before a position, or #f at the start of what can be reached.
(define (%writing-char-before position)
  (and (> position (point-min)) (char-after (- position 1))))

;; Whether the hyphens that end at point are not prose, and stay as they
;; are when one more is typed. They are the start of a rule or of the
;; fence of a front matter, if only blanks are before them in the line.
;; They mark a rule of a table, a comment or an option of a program, if
;; one of | < ! and the backquote is before them. And they end a comment
;; that the line has the start of.
(define (%writing-hyphens-stay?)
  (let* ((line-start (line-beginning-position))
         (run-start (let loop ((at (point)))
                      (if (and (> at line-start)
                               (equal? (char-after (- at 1)) "-"))
                          (loop (- at 1))
                          at)))
         (before (buffer-substring line-start run-start)))
    (or (equal? (string-trim-left before) "")
        (member (%writing-char-before run-start) '("|" "<" "!" "`"))
        (and (string-search before "<!--") #t))))

;; Inserts what a key says, as the key by itself does, the prefix
;; argument and all.
(define (%writing-insert-plain)
  (call-command 'self-insert-command))

(define-command (writing-double-quote)
  "Insert a curly double quote: an opening one after a space or at the
start, and else a closing one. With a prefix argument, straight ones."
  (if (prefix-arg-given?)
      (%writing-insert-plain)
      (insert (if (%writing-opens? (%writing-char-before (point))) "“" "”"))))

(define-command (writing-single-quote)
  "Insert a curly single quote: an opening one after a space or at the
start, and else a closing one, which is the apostrophe too. With a prefix
argument, straight ones."
  (if (prefix-arg-given?)
      (%writing-insert-plain)
      (insert (if (%writing-opens? (%writing-char-before (point))) "‘" "’"))))

(define-command (writing-hyphen)
  "Insert a hyphen. After a hyphen in a line of prose it makes an em dash
of the two. Hyphens stay hyphens where they are not prose: at the start of
a line, as for a rule, and after one of | < ! and the backquote, as in a
table, a comment and the option of a program."
  (if (and (not (prefix-arg-given?))
           (equal? (%writing-char-before (point)) "-")
           (not (%writing-hyphens-stay?)))
      (begin (delete-region (- (point) 1) (point))
             (insert "—"))
      (%writing-insert-plain)))

(define-key 'writing-helpers-mode "\"" 'writing-double-quote)
(define-key 'writing-helpers-mode "'" 'writing-single-quote)
(define-key 'writing-helpers-mode "-" 'writing-hyphen)

;;; After each command

;; With the typewriter, point is brought to the middle row when a command
;; has moved it in the text: not when the window was scrolled, which
;; moves point only to keep it in the window, and not when another window
;; on the buffer was selected, which has a point of its own.
(define (%writing-typewriter)
  (let* ((state (%writing-state))
         (was (%writing-place state))
         (window (selected-window)))
    (when (and was
               (equal? (car was) window)
               (not (equal? (cadr was) (point)))
               (equal? (caddr was) (window-start)))
      (call-command 'recenter-top-bottom))
    (%writing-set-place! state (list window (point) (window-start)))))

(define (%writing-after-command)
  (when (and (minor-mode-enabled? 'writing-mode)
             (option 'writing-typewriter))
    (%writing-typewriter))
  (when (minor-mode-enabled? 'writing-helpers-mode)
    (%writing-count-later)))

(add-hook! 'post-command-hook %writing-after-command)

;;; Turning the modes on and off

;; The column of the mode, or #f if the option is not a width.
(define (%writing-column)
  (let ((width (option 'writing-width)))
    (and (exact-integer? width) (<= 1 width 10000) width)))

(define (%writing-toggled)
  (let ((state (%writing-state)))
    (cond
     [(not (minor-mode-enabled? 'writing-mode))
      ;; The buffer has the column that holds everywhere again, which is
      ;; none unless one was set.
      (kill-local! 'body-width)
      (when (%writing-helpers state)
        (disable-mode! 'writing-helpers-mode))]
     [(not (%writing-column))
      (disable-mode! 'writing-mode)
      (error "writing-width is not a number of columns from 1 to 10000")]
     [else
      (set-local! 'body-width (%writing-column))
      (when (and (option 'writing-prose-helpers)
                 (not (minor-mode-enabled? 'writing-helpers-mode)))
        (enable-mode! 'writing-helpers-mode)
        (%writing-set-helpers! state #t))])))

(add-hook! 'writing-mode-hook %writing-toggled)

;; Another major mode takes away the options that the buffer had for
;; itself, the column among them, and leaves the minor modes on.
(add-hook! 'change-major-mode-hook
  (lambda ()
    (when (and (minor-mode-enabled? 'writing-mode) (%writing-column))
      (set-local! 'body-width (%writing-column)))))

(define (%writing-helpers-toggled)
  (let ((state (%writing-state)))
    (cond
     [(minor-mode-enabled? 'writing-helpers-mode)
      (unless (minor-mode-enabled? 'spell-mode)
        (spell-in-text)
        (%writing-set-spell! state (minor-mode-enabled? 'spell-mode)))
      (%writing-show-count!)]
     [else
      ;; Turned off, by writing-mode or by hand, they are no longer what
      ;; writing-mode turned on.
      (%writing-set-helpers! state #f)
      (when (%writing-spell state)
        (disable-mode! 'spell-mode))
      (when (%writing-timer state)
        (cancel-timer! (%writing-timer state))
        (%writing-set-timer! state #f))
      ;; The words in the mode line go, if they are still what it shows.
      (when (and (mode-line-text)
                 (equal? (mode-line-text) (%writing-shown state)))
        (set-mode-line-text! #f))
      (%writing-set-shown! state #f)
      (%writing-set-tick! state #f)])))

(add-hook! 'writing-helpers-mode-hook %writing-helpers-toggled)

;; Spelling that is turned off, by the helpers or by hand, is no longer
;; what the helpers turned on.
(add-hook! 'spell-mode-hook
  (lambda ()
    (unless (minor-mode-enabled? 'spell-mode)
      (let ((state (hash-table-ref %writing-buffers (buffer-name) #f)))
        (when state (%writing-set-spell! state #f))))))

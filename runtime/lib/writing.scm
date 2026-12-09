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
  "How many columns wide the text of writing-mode is. The mode reads it
when it is turned on.")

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

(define-minor-mode writing-helpers-mode ""
  "Help with prose as it is typed: the mode line says how many words the
buffer has, `\"` and `'` are typed as curly quotes, a second `-` makes an
em dash, and the spelling is checked. `C-q` before one of these keys types
what the key says. `writing-mode` turns it on with itself if the option
`writing-prose-helpers` is set.")

;;; What is remembered of a buffer, by its name

(define-record-type writing-state
  (%make-writing-state point tick shown helpers spell)
  writing-state?
  ;; Where point was after the last command, for the typewriter.
  (point %writing-point %writing-set-point!)
  ;; The tick that the words were last counted at.
  (tick %writing-tick %writing-set-tick!)
  ;; What the mode line was last given to show, to know it as ours.
  (shown %writing-shown %writing-set-shown!)
  ;; Whether writing-mode turned the helpers on, and the helpers the
  ;; spelling: each turns off what it turned on, and nothing else.
  (helpers %writing-helpers %writing-set-helpers!)
  (spell %writing-spell %writing-set-spell!))

(define %writing-buffers (make-hash-table))

(define (%writing-state)
  (let ((name (buffer-name)))
    (or (hash-table-ref %writing-buffers name #f)
        (let ((state (%make-writing-state #f #f #f #f #f)))
          (hash-table-set! %writing-buffers name state)
          state))))

(add-hook! 'kill-buffer-hook
  (lambda (name) (hash-table-delete! %writing-buffers name)))
(add-hook! 'rename-buffer-hook
  (lambda (old new) (move-buffer-key! %writing-buffers old new)))

;;; Words
;;;
;;; The words are counted when the text has been left alone for a moment,
;;; not after every key: counting reads the whole buffer.

(define %writing-count-delay 300)

;; The timer that counts, and the buffer that it counts for.
(define %writing-count-timer #f)

(define (writing-word-count)
  "The number of words in the current buffer."
  (word-count))

;; Shows text in the mode line, if the mode line has nothing to say that
;; other code put there: the place is one that modes share.
(define (%writing-show! text)
  (let ((state (%writing-state)))
    (when (or (not (mode-line-text))
              (equal? (mode-line-text) (%writing-shown state)))
      (set-mode-line-text! text)
      (%writing-set-shown! state text))))

(define (%writing-show-count!)
  (let ((state (%writing-state))
        (count (word-count)))
    (%writing-set-tick! state (buffer-tick))
    (%writing-show! (string-append (number->string count)
                                   (if (= count 1) " word" " words")))))

(define (%writing-count-later)
  (unless (equal? (%writing-tick (%writing-state)) (buffer-tick))
    (when %writing-count-timer (cancel-timer! %writing-count-timer))
    (let ((name (buffer-name)))
      (set! %writing-count-timer
            (run-after %writing-count-delay
              (lambda ()
                (set! %writing-count-timer #f)
                (when (and (equal? (buffer-name) name)
                           (minor-mode-enabled? 'writing-helpers-mode))
                  (%writing-show-count!))))))))

;;; Curly quotes and dashes
;;;
;;; The keys " ' and - are those of writing-helpers-mode, so that a quote
;;; is curled when it is typed, and not afterwards.

(define (%writing-opens? before)
  ;; A quote opens after nothing, a space or an opening bracket.
  (or (not before)
      (member before '(" " "\n" "\t" "(" "[" "{" "—" "“" "‘"))))

(define (%writing-before)
  ;; The char before point, or #f at the start.
  (and (> (point) (point-min)) (char-after (- (point) 1))))

;; Whether the line holds nothing but hyphens up to point: the start of a
;; rule or of the fence of a front matter, which is not prose.
(define (%writing-only-hyphens?)
  (let ((before (buffer-substring (line-beginning-position) (point))))
    (equal? before (make-string (string-length before) #\-))))

(define-command (writing-double-quote)
  "Insert a curly double quote: an opening one after a space or at the
start, and else a closing one."
  (insert (if (%writing-opens? (%writing-before)) "“" "”")))

(define-command (writing-single-quote)
  "Insert a curly single quote: an opening one after a space or at the
start, and else a closing one, which is the apostrophe too."
  (insert (if (%writing-opens? (%writing-before)) "‘" "’")))

(define-command (writing-hyphen)
  "Insert a hyphen. After a hyphen in a line of prose it makes an em dash
of the two; hyphens that start a line stay hyphens, as for a rule."
  (if (and (equal? (%writing-before) "-")
           (not (%writing-only-hyphens?)))
      (begin (delete-region (- (point) 1) (point))
             (insert "—"))
      (insert "-")))

(define-key 'writing-helpers-mode "\"" 'writing-double-quote)
(define-key 'writing-helpers-mode "'" 'writing-single-quote)
(define-key 'writing-helpers-mode "-" 'writing-hyphen)

;;; After each command

(define (%writing-after-command)
  (when (and (minor-mode-enabled? 'writing-mode)
             (option 'writing-typewriter))
    ;; Only when point moved: a window that is scrolled by itself, as with
    ;; the wheel, is left where it was scrolled to.
    (let ((state (%writing-state)))
      (unless (equal? (%writing-point state) (point))
        (%writing-set-point! state (point))
        (call-command 'recenter-top-bottom))))
  (when (minor-mode-enabled? 'writing-helpers-mode)
    (%writing-count-later)))

(add-hook! 'post-command-hook %writing-after-command)

;;; Turning the modes on and off

(define (%writing-toggled)
  (let ((state (%writing-state)))
    (cond
     [(minor-mode-enabled? 'writing-mode)
      (set-local! 'body-width (option 'writing-width))
      (when (and (option 'writing-prose-helpers)
                 (not (minor-mode-enabled? 'writing-helpers-mode)))
        (%writing-set-helpers! state #t)
        (enable-mode! 'writing-helpers-mode))]
     [else
      (set-local! 'body-width #f)
      (when (%writing-helpers state)
        (%writing-set-helpers! state #f)
        (disable-mode! 'writing-helpers-mode))])))

(add-hook! 'writing-mode-hook %writing-toggled)

(define (%writing-helpers-toggled)
  (let ((state (%writing-state)))
    (cond
     [(minor-mode-enabled? 'writing-helpers-mode)
      (unless (minor-mode-enabled? 'spell-mode)
        (spell-in-text)
        (%writing-set-spell! state (minor-mode-enabled? 'spell-mode)))
      (%writing-show-count!)]
     [else
      (when (%writing-spell state)
        (%writing-set-spell! state #f)
        (disable-mode! 'spell-mode))
      ;; The words in the mode line go, if they are still what it shows.
      (when (and (mode-line-text)
                 (equal? (mode-line-text) (%writing-shown state)))
        (set-mode-line-text! #f))
      (%writing-set-shown! state #f)
      (%writing-set-tick! state #f)])))

(add-hook! 'writing-helpers-mode-hook %writing-helpers-toggled)

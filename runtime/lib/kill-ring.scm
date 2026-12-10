;;; Browsing the kill ring.
;;;
;;; `C-c y` shows the entries of the kill ring, newest first, with what
;;; other programs copied among them: it is the history of the clipboard
;;; that other programs have a panel for. Of a long entry the first lines
;;; are shown. `RET` inserts the entry, all of it, where point was, `d`
;;; takes it off the ring, `n` and `p` go from one to the next and `g`
;;; shows the ring as it is now.

(module kill-ring)

(define-option 'kill-ring-browser-lines 8
  "How many lines of an entry the kill ring buffer shows; `RET` inserts all of it.")

(define %buffer-name-of-ring "*Kill Ring*")

;; The buffer that the ring was last shown from, which `RET` inserts into.
(define %source #f)

;; What the buffer shows: the entries as they were when it was drawn, and
;; for each where its heading starts and where its text does. Other
;; programs put entries on the ring while the buffer is open, so an entry
;; is known by its text and not by its place on the ring.
(define %shown '())
(define %headings '())
(define %texts '())

;; The lines of a text. A newline at its end ends the last line and starts
;; no other.
(define (%lines-of text)
  (let ((parts (string-split text #\newline)))
    (if (and (pair? parts) (string-suffix? "\n" text))
        (list-head parts (- (length parts) 1))
        parts)))

;; The first lines of an entry, with a note of how many are left out.
(define (%excerpt text)
  (let* ((limit (max 1 (option 'kill-ring-browser-lines)))
         (lines (%lines-of text))
         (more (- (length lines) limit)))
    (if (<= more 0)
        text
        (string-append (string-join (list-head lines limit) "\n")
                       "\n[" (number->string more)
                       (if (= more 1) " more line]" " more lines]")))))

(define (%heading n text)
  (let ((chars (string-length text)))
    (string-append "── " (number->string n) " ── " (number->string chars)
                   (if (= chars 1) " char\n" " chars\n"))))

(define (%render! entries)
  (let loop ((rest entries) (n 1) (at 0) (starts '()) (texts '()) (parts '()))
    (if (null? rest)
        (begin
          (set! %shown entries)
          (set! %headings (reverse starts))
          (set! %texts (reverse texts))
          (%replace-buffer-text!
           (if (null? entries)
               "The kill ring is empty.\n"
               (apply string-append (reverse parts)))))
        (let* ((title (%heading n (car rest)))
               (part (string-append title (%excerpt (car rest)) "\n\n")))
          (loop (cdr rest) (+ n 1) (+ at (string-length part))
                (cons at starts) (cons (+ at (string-length title)) texts)
                (cons part parts))))))

;; The index of the entry that point is in, its heading and the empty line
;; after it being part of it, or #f if no entry is shown.
(define (%index-at-point)
  (let loop ((starts %headings) (index #f) (n 0))
    (if (or (null? starts) (> (car starts) (point)))
        index
        (loop (cdr starts) n (+ n 1)))))

(define (%in-the-browser!)
  (unless (eq? (major-mode) 'kill-ring-mode)
    (error "This command is for the buffer that shows the kill ring")))

;; The text of the entry at point, or an error if there is none.
(define (%entry-at-point)
  (%in-the-browser!)
  (let ((index (%index-at-point)))
    (if index
        (list-ref %shown index)
        (error "No entry here"))))

(define-major-mode kill-ring-mode special-mode "Kill Ring"
  "Major mode of the buffer that shows the kill ring."
  (set-buffer-read-only! #t))

;; Its lines are things that are pressed, not text: the pointer is an
;; arrow over them.
(add-hook! 'kill-ring-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))

;; Draws the ring as it is now, with point on the entry of an index, or on
;; the last one if there are fewer.
(define (%refresh! index)
  (%render! (kill-ring-entries))
  (goto-char (if (null? %headings)
                 0
                 (list-ref %texts (min index (- (length %texts) 1))))))

(define-command (browse-kill-ring)
  "Show the kill ring in a buffer, newest entry first, with the first lines
of each. `RET` inserts the entry at point, all of it, where point was
before, and `d` takes it off the ring."
  (let ((from (buffer-name)))
    (switch-to-buffer %buffer-name-of-ring)
    (unless (eq? (major-mode) 'kill-ring-mode)
      (kill-ring-mode))
    (unless (equal? from %buffer-name-of-ring)
      (set! %source from))
    (%refresh! 0)))

(define-command (kill-ring-insert)
  "Insert the entry at point into the buffer that the kill ring was shown
from."
  (let ((text (%entry-at-point)))
    (unless (and %source (member %source (buffer-list)))
      (error "The buffer that the kill ring was shown from is gone"))
    (switch-to-buffer %source)
    (insert text)))

;; Where the entry that is shown at an index is on the ring now, or #f if
;; it is there no more. That is further back if something was copied since
;; the buffer was drawn. The same text may be on the ring more than once:
;; the entry meant is the one with as many like it after it as when it
;; was shown, since what is new comes in front.
(define (%place-on-ring text index)
  (define (places entries from)
    (let loop ((entries entries) (at from) (found '()))
      (cond [(null? entries) found]
            [(string=? (car entries) text)
             (loop (cdr entries) (+ at 1) (cons at found))]
            [else (loop (cdr entries) (+ at 1) found)])))
  ;; Both lists are last place first.
  (let ((after (length (places (list-tail %shown (+ index 1)) 0)))
        (now (places (kill-ring-entries) 0)))
    (and (< after (length now))
         (list-ref now after))))

(define-command (kill-ring-delete)
  "Take the entry at point off the kill ring."
  (let* ((text (%entry-at-point))
         (index (%index-at-point))
         (place (%place-on-ring text index)))
    (when place
      (kill-ring-remove! place))
    (%refresh! index)))

(define-command (kill-ring-next)
  "Go to the next entry."
  (%in-the-browser!)
  (let ((index (%index-at-point)))
    (when (and index (< (+ index 1) (length %headings)))
      (goto-char (list-ref %texts (+ index 1))))))

(define-command (kill-ring-previous)
  "Go to the previous entry."
  (%in-the-browser!)
  (let ((index (%index-at-point)))
    (when (and index (> index 0))
      (goto-char (list-ref %texts (- index 1))))))

(for-each
 (lambda (binding) (define-key 'kill-ring-mode (car binding) (cadr binding)))
 '(("RET" kill-ring-insert) ("d" kill-ring-delete)
   ("n" kill-ring-next) ("p" kill-ring-previous) ("g" browse-kill-ring)))

(global-set-key "C-c y" 'browse-kill-ring)

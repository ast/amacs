;;; Browsing the kill ring.
;;;
;;; `C-c y` shows every entry of the kill ring in full, newest first, with
;;; what another program copied among them. `RET` inserts the entry where
;;; point was, `d` takes it off the ring, `n` and `p` go from one to the
;;; next. It is the clipboard history that other programs have a panel for.

(define-option 'kill-ring-browser-lines 8
  "How many lines of an entry the kill ring buffer shows; `RET` inserts all of it.")

;; The first lines of a text, with a note of how many are left out.
(define (%kill-ring-excerpt text)
  (let* ((limit (option 'kill-ring-browser-lines))
         (lines (string-split text #\newline)))
    (if (<= (length lines) limit)
        text
        (string-append
         (string-join (list-head lines limit) "\n")
         "\n[" (number->string (- (length lines) limit)) " more lines]"))))

(define %kill-ring-source #f)   ; the buffer to insert into
(define %kill-ring-starts '())  ; where each entry's text starts, in order

(define (%kill-ring-render! entries)
  (let ((starts '()) (parts '()) (at 0))
    (let loop ((entries entries) (n 1))
      (unless (null? entries)
        (let* ((header (string-append "── " (number->string n) " ── "
                                      (number->string (string-length (car entries)))
                                      " chars\n"))
               (body (string-append (%kill-ring-excerpt (car entries)) "\n\n")))
          (set! starts (cons (+ at (string-length header)) starts))
          (set! parts (cons body (cons header parts)))
          (set! at (+ at (string-length header) (string-length body)))
          (loop (cdr entries) (+ n 1)))))
    (set! %kill-ring-starts (reverse starts))
    (%replace-buffer-text!
     (if (null? entries)
         "The kill ring is empty.\n"
         (apply string-append (reverse parts))))))

;; The index of the entry that point is in, counted from 0.
(define (%kill-ring-index)
  (let loop ((starts %kill-ring-starts) (index -1) (found #f))
    (cond [(null? starts) (or found (if (>= index 0) index #f))]
          [(<= (car starts) (point)) (loop (cdr starts) (+ index 1) (+ index 1))]
          [else (or found 0)])))

(define-major-mode kill-ring-mode special-mode "Kill Ring"
  "Major mode of the buffer that shows the kill ring."
  (set-buffer-read-only! #t))

(define (%kill-ring-refresh! index)
  (%kill-ring-render! (kill-ring-entries))
  (goto-char (if (and (pair? %kill-ring-starts) index)
                 (list-ref %kill-ring-starts
                           (min index (- (length %kill-ring-starts) 1)))
                 0)))

(define-command (browse-kill-ring)
  "Show the kill ring in a buffer, every entry in full. `RET` inserts the
entry at point where point was, `d` takes it off the ring."
  (let ((source (buffer-name)))
    (switch-to-buffer "*Kill Ring*")
    (unless (eq? (major-mode) 'kill-ring-mode)
      (kill-ring-mode))
    (unless (equal? source "*Kill Ring*")
      (set! %kill-ring-source source))
    (%kill-ring-refresh! 0)))

(define-command (kill-ring-insert)
  "Insert the entry at point into the buffer that the kill ring was
browsed from."
  (let* ((index (%kill-ring-index))
         (entries (kill-ring-entries)))
    (if (not (and index (< index (length entries))))
        (error "No entry here")
        (let ((text (list-ref entries index)))
          (switch-to-buffer (or %kill-ring-source "*scratch*"))
          (insert text)))))

(define-command (kill-ring-delete)
  "Take the entry at point off the kill ring."
  (let ((index (%kill-ring-index)))
    (when index
      (kill-ring-remove! index)
      (%kill-ring-refresh! index))))

(define-command (kill-ring-next)
  "Go to the next entry."
  (let ((index (%kill-ring-index)))
    (when (and index (< (+ index 1) (length %kill-ring-starts)))
      (goto-char (list-ref %kill-ring-starts (+ index 1))))))

(define-command (kill-ring-previous)
  "Go to the previous entry."
  (let ((index (%kill-ring-index)))
    (when (and index (> index 0))
      (goto-char (list-ref %kill-ring-starts (- index 1))))))

(for-each
 (lambda (binding) (define-key 'kill-ring-mode (car binding) (cadr binding)))
 '(("RET" kill-ring-insert) ("d" kill-ring-delete)
   ("n" kill-ring-next) ("p" kill-ring-previous) ("g" browse-kill-ring)))

(global-set-key "C-c y" 'browse-kill-ring)

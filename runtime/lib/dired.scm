;;; The file manager: a buffer that lists a directory, with keys that act
;;; on the files. Two of them side by side work as two panes: copying and
;;; moving go to the other one unless told otherwise.

(module dired
  (export dired-row dired-row? dired-row-path dired-row-name
          dired-row-kind dired-row-size dired-row-changed
          dired-row-link dired-row-runs? dired-row-depth dired-state
          dired-state? dired-state-directory dired-state-rows
          dired-state-positions dired-state-marks dired-state-expanded
          dired-state-filter dired-state-hidden? %dired-set-hidden!
          dired-state-order %dired-buffers dired-directory %dired-join
          %dired-size %dired-icon-table dired-row-at-point
          dired-file-at-point dired-directory-at-point
          dired-marked-files dired-refresh %dired-refresh-all
          dired-open %visit-directory %dired-visit %dired-describe
          %dired-clear-marks! dired-transfer dired-transfer?
          dired-transfer-verb dired-transfer-pairs
          dired-transfer-arrived dired-transfer-promise
          dired-transfer-cancelled? %dired-transfers))

(define-option 'dired-show-hidden #t
  "Whether the file manager lists the files whose names start with a dot.")

(define-option 'dired-icons #t
  "Whether the file manager shows an icon before each name. The icons are
glyphs of the Nerd Fonts.")

(define-option 'dired-reuse-buffer #t
  "Whether going to another directory in the file manager replaces the
buffer, rather than leaving a buffer for each directory visited.")

(define-option 'dired-quick-access
  '(("h" "~" "Home") ("d" "~/Downloads" "Downloads") ("s" "~/src" "Source"))
  "Directories that the file manager goes to by a key: lists of the key, the
directory and a name for it. They are also offered as where to when files
are copied or moved.")

(define-option 'dired-open-program "xdg-open"
  "The program that the file manager opens files with that are not text,
such as pictures: it is given the name of the file. xdg-open hands the file
to the program that the desktop uses for its kind.")

(define-option 'dired-confirm-drop #t
  "Whether the file manager asks before it moves or copies the files that
were dragged with the pointer.")

(set-face! 'dired-header 'bold #t)
(set-face! 'dired-header-part 'bold #t 'underline #t)
(set-face! 'dired-directory 'fg 'blue 'bold #t)
(set-face! 'dired-symlink 'fg 'cyan)
(set-face! 'dired-executable 'fg 'green)
(set-face! 'dired-detail 'fg 'fg-dim)
(set-face! 'dired-mark 'fg 'magenta 'bold #t)
(set-face! 'dired-marked 'fg 'magenta 'bold #t)
(set-face! 'dired-flag 'fg 'red 'bold #t)
(set-face! 'dired-flagged 'fg 'red 'bold #t)

;;; What a buffer of the file manager knows

(define-record-type dired-row
  (%make-dired-row path name kind size changed link runs depth)
  dired-row?
  (path dired-row-path)
  (name dired-row-name)
  (kind dired-row-kind)
  (size dired-row-size)
  (changed dired-row-changed)
  (link dired-row-link)
  (runs dired-row-runs?)
  (depth dired-row-depth))

(define-record-type <dired-state>
  (%make-dired-state directory rows positions marks expanded filter hidden order)
  dired-state?
  (directory dired-state-directory)
  ;; The rows as shown, and where the name of each starts in the buffer.
  (rows dired-state-rows %dired-set-rows!)
  (positions dired-state-positions %dired-set-positions!)
  ;; The mark of each marked path: #\* or #\D.
  (marks dired-state-marks)
  ;; The directories whose contents are shown under them.
  (expanded dired-state-expanded)
  (filter dired-state-filter %dired-set-filter!)
  (hidden dired-state-hidden? %dired-set-hidden!)
  (order dired-state-order %dired-set-order!))

;; The state of each buffer of the file manager, by buffer name.
(define %dired-buffers (make-hash-table))

(add-hook! 'rename-buffer-hook
  (lambda (old new) (move-buffer-key! %dired-buffers old new)))

;; Directories visited, the latest first.
(define %dired-history '())

(define (dired-state)
  "What the file manager knows about the current buffer. It is an error if
the buffer is not one of its own."
  (or (hash-table-ref %dired-buffers (buffer-name))
      (error "This buffer does not list a directory")))

(define (dired-directory)
  "The directory that the current buffer lists."
  (dired-state-directory (dired-state)))

;;; Listing

(define (%dired-join directory name)
  (if (string-suffix? "/" directory)
      (string-append directory name)
      (string-append directory "/" name)))

(define (%dired-size bytes)
  (let loop ((size bytes) (units '("" "K" "M" "G" "T" "P")))
    (cond
      [(and (< size 1024) (equal? (car units) "")) (number->string size)]
      [(or (< size 1024) (null? (cdr units)))
       (string-append
        (if (< size 10)
            (number->string (/ (round (* size 10.0)) 10))
            (number->string (exact (round size))))
        (car units))]
      [else (loop (/ size 1024.0) (cdr units))])))

;; Glyphs of the Nerd Fonts, written by number so that they survive editors
;; and terminals that cannot show them.
(define %dired-icon-table
  '(("rs" . "\xe7a8;") ("py" . "\xe73c;") ("go" . "\xe627;")
    ("c" . "\xe61e;") ("h" . "\xe61e;") ("cpp" . "\xe61d;") ("cc" . "\xe61d;")
    ("hpp" . "\xe61d;") ("js" . "\xe781;") ("ts" . "\xe628;") ("tsx" . "\xe628;")
    ("el" . "\xe632;") ("scm" . "\xe6b1;") ("org" . "\xe633;")
    ("nix" . "\xf313;") ("md" . "\xe73e;") ("json" . "\xe60b;")
    ("toml" . "\xe615;") ("yaml" . "\xe615;") ("yml" . "\xe615;")
    ("conf" . "\xe615;") ("ini" . "\xe615;")
    ("sh" . "\xe795;") ("bash" . "\xe795;") ("zsh" . "\xe795;")
    ("lock" . "\xf023;") ("html" . "\xe736;") ("css" . "\xe749;")
    ("png" . "\xf1c5;") ("jpg" . "\xf1c5;") ("jpeg" . "\xf1c5;")
    ("gif" . "\xf1c5;") ("svg" . "\xf1c5;") ("webp" . "\xf1c5;")
    ("pdf" . "\xf1c1;") ("zip" . "\xf1c6;") ("gz" . "\xf1c6;")
    ("xz" . "\xf1c6;") ("tar" . "\xf1c6;") ("zst" . "\xf1c6;")
    ("bz2" . "\xf1c6;") ("tgz" . "\xf1c6;") ("7z" . "\xf1c6;")
    ("txt" . "\xf0f6;")
    ("log" . "\xf0f6;")))

(define %dired-directory-icon "\xf07b;")
(define %dired-open-directory-icon "\xf07c;")
(define %dired-file-icon "\xf016;")

(define (%dired-icon row open?)
  (if (eq? (dired-row-kind row) 'directory)
      (if open? %dired-open-directory-icon %dired-directory-icon)
      (let* ((parts (string-split (dired-row-name row) #\.))
             (found (and (pair? (cdr parts))
                         (assoc (string-downcase (last parts)) %dired-icon-table))))
        (if found (cdr found) %dired-file-icon))))

(define (%dired-sorted state entries)
  (let* ((less? (case (dired-state-order state)
                  [(time) (lambda (a b) (> (cadddr a) (cadddr b)))]
                  [(size) (lambda (a b) (> (caddr a) (caddr b)))]
                  [else #f]))
         (ordered (if less? (list-sort less? entries) entries)))
    ;; Directories come first, as in a file manager with two panes.
    (append (filter (lambda (entry) (eq? (cadr entry) 'directory)) ordered)
            (remove (lambda (entry) (eq? (cadr entry) 'directory)) ordered))))

;; The rows for a directory and for the expanded directories in it.
(define (%dired-collect state directory depth)
  (let* ((wanted (dired-state-filter state))
         (entries
          (filter
           (lambda (entry)
             (and (or (dired-state-hidden? state)
                      (not (string-prefix? "." (car entry))))
                  ;; Narrowing applies to the directory itself only.
                  (or (> depth 0) (not wanted)
                      (string-contains? (string-downcase (car entry))
                                        (string-downcase wanted)))))
           (directory-entries directory))))
    (append-map
     (lambda (entry)
       (let* ((path (%dired-join directory (car entry)))
              (row (%make-dired-row path (car entry) (cadr entry) (caddr entry)
                                    (cadddr entry) (list-ref entry 4)
                                    (list-ref entry 5) depth)))
         (if (and (eq? (cadr entry) 'directory)
                  (hash-table-contains? (dired-state-expanded state) path))
             (cons row (guard (e (#t '()))
                         (%dired-collect state path (+ depth 1))))
             (list row))))
     (%dired-sorted state entries))))

(define (%dired-name-face row mark)
  (cond [(eqv? mark #\*) 'dired-marked]
        [(eqv? mark #\D) 'dired-flagged]
        [(dired-row-link row) 'dired-symlink]
        [(eq? (dired-row-kind row) 'directory) 'dired-directory]
        [(dired-row-runs? row) 'dired-executable]
        [else #f]))

;; Reads the directory of a buffer of the file manager and shows it there.
;; A directory on another host is waited for, so the buffer is made the
;; current one only once it has been read, and may be gone by then.
(define (%dired-render buffer state #:optional target)
  (let ((rows (%dired-collect state (dired-state-directory state) 0)))
    (when (and (member buffer (buffer-list))
               (eq? state (hash-table-ref %dired-buffers buffer)))
      (with-current-buffer buffer
        (%dired-show state rows target)))))

;; Writes rows into the current buffer and puts point on the row of a path
;; (`target`, or #f), or else on the row it was on, or
;; else on the first.
(define (%dired-show state rows target)
  (let* ((previous (and (pair? (vector->list (dired-state-rows state)))
                        (%dired-row-index state)))
         (keep (cond [target target]
                     [previous (dired-row-path
                                (vector-ref (dired-state-rows state) previous))]
                     [else #f]))
         (icons (option 'dired-icons))
         (parts '())
         (faces '())
         (positions '())
         (at 0))
    (define (emit! text face)
      (let ((end (+ at (string-length text))))
        (when face (set! faces (cons (list at end face) faces)))
        (set! parts (cons text parts))
        (set! at end)))
    ;; The parts of the directory's name are places to go with the pointer,
    ;; and look it.
    (let loop ((parts (string-split (abbreviate-file-name (dired-state-directory state))
                                    #\/))
               (first? #t))
      (unless (null? parts)
        (unless first? (emit! "/" 'dired-header))
        (unless (string-null? (car parts)) (emit! (car parts) 'dired-header-part))
        (loop (cdr parts) #f)))
    (emit! (string-append
            ":"
            (if (dired-state-filter state)
                (string-append "  (narrowed to " (dired-state-filter state) ")")
                "")
            "\n")
           #f)
    (for-each
     (lambda (row)
       (let ((mark (hash-table-ref (dired-state-marks state) (dired-row-path row))))
         (emit! (if mark (string mark) " ")
                (and mark (if (eqv? mark #\D) 'dired-flag 'dired-mark)))
         (emit! (string-append
                 " "
                 (string-pad-left (%dired-size (dired-row-size row)) 6)
                 "  "
                 (format-time (dired-row-changed row) "%Y-%m-%d %H:%M")
                 "  ")
                'dired-detail)
         (emit! (make-string (* 2 (dired-row-depth row)) #\space) #f)
         (emit! (cond [(not (eq? (dired-row-kind row) 'directory)) "  "]
                      [(hash-table-contains? (dired-state-expanded state)
                                             (dired-row-path row))
                       "▾ "]
                      [else "▸ "])
                'dired-detail)
         (when icons
           (emit! (string-append
                   (%dired-icon row (hash-table-contains? (dired-state-expanded state)
                                                          (dired-row-path row)))
                   " ")
                  (%dired-name-face row mark)))
         (set! positions (cons at positions))
         (emit! (dired-row-name row) (%dired-name-face row mark))
         (when (dired-row-link row)
           (emit! (string-append " -> " (dired-row-link row)) 'dired-detail))
         (emit! "\n" #f)))
     rows)
    (%replace-buffer-text! (apply string-append (reverse parts)))
    (for-each (lambda (face) (apply add-face! face)) faces)
    (%dired-set-rows! state (list->vector rows))
    (%dired-set-positions! state (list->vector (reverse positions)))
    (let ((index (or (and keep
                          (list-index (lambda (row) (equal? (dired-row-path row) keep))
                                      rows))
                     (and previous (min previous (- (length rows) 1)))
                     0)))
      (when (pair? rows)
        (goto-char (vector-ref (dired-state-positions state) (max index 0)))))))

;; The index of the row that point is on, or #f on the header.
(define (%dired-row-index state)
  (let ((index (- (line-number-at-pos) 2)))
    (and (>= index 0)
         (< index (vector-length (dired-state-rows state)))
         index)))

(define (dired-row-at-point)
  "The row of the file that point is on in the file manager. It is an error
if point is on no file."
  (let* ((state (dired-state))
         (index (%dired-row-index state)))
    (if index
        (vector-ref (dired-state-rows state) index)
        (error "There is no file on this line"))))

(define (dired-file-at-point)
  "The full name of the file that point is on in the file manager."
  (dired-row-path (dired-row-at-point)))

(define (dired-directory-at-point)
  "The directory that point is on in the file manager, or the listing's own
directory when point is on a file or on no file."
  (let* ((state (dired-state))
         (index (%dired-row-index state))
         (row (and index (vector-ref (dired-state-rows state) index))))
    (if (and row (eq? (dired-row-kind row) 'directory))
        (dired-row-path row)
        (dired-directory))))

(define (dired-marked-files)
  "The full names of the files marked with *, in the order listed; if none
is marked, the file that point is on."
  (let* ((state (dired-state))
         (marked (filter (lambda (path)
                           (eqv? (hash-table-ref (dired-state-marks state) path) #\*))
                         (map dired-row-path (vector->list (dired-state-rows state))))))
    (if (null? marked)
        (list (dired-file-at-point))
        marked)))

(define (dired-refresh #:optional target)
  "Reads the directory of the current buffer again. Point stays on the same
file, or goes to the one named by the optional argument. A directory on
another host is read while the editor goes on working."
  (%dired-render (buffer-name) (dired-state) target))

;; Shows the current buffer again from what is known, without reading the
;; directory: for what changes the marks only.
(define (%dired-redraw)
  (let ((state (dired-state)))
    (%dired-show state (vector->list (dired-state-rows state)) #f)))

;; Whether a directory can be read without first reaching its host.
(define (%dired-at-hand? directory)
  (let ((host (file-remote-prefix directory)))
    (or (not host)
        (equal? (assoc host (remote-hosts)) (list host "connected")))))

;; Reads again every directory that is listed in a buffer, after files
;; have changed. A host that is not connected is not waited for.
(define (%dired-refresh-all)
  (for-each
   (lambda (name)
     (let ((state (hash-table-ref %dired-buffers name)))
       (cond
        [(not (member name (buffer-list))) (hash-table-delete! %dired-buffers name)]
        [(%dired-at-hand? (dired-state-directory state))
         (guard (e (#t #f)) (%dired-render name state))])))
   (hash-table-keys %dired-buffers)))

;;; Opening

(define (%dired-buffer-name directory)
  (let ((short (abbreviate-file-name directory)))
    (if (string-suffix? "/" short) short (string-append short "/"))))

;; The name of a directory that is there, or an error. One on another
;; host is waited for, which is also when its host is reached, and its
;; name is made whole: /ssh:host: is the home directory there.
(define (%dired-find-directory directory)
  (cond
   [(file-remote? directory)
    (unless (%dired-at-hand? directory)
      (message "Reaching " (or (file-remote-prefix directory) directory) "..."))
    (let ((found (%file-job 'directory directory)))
      (message "")
      found)]
   [(file-directory? directory) directory]
   [else (error (string-append directory " is not a directory"))]))

(define (dired-open directory #:optional target)
  "Shows a directory in the file manager, in the selected window. The
optional argument is the full name of a file to put point on."
  (let* ((directory (%dired-find-directory (expand-file-name directory)))
         (name (%dired-buffer-name directory))
         (from (buffer-name))
         ;; The buffer left is not kept, unless another window shows it.
         (replacing (and (option 'dired-reuse-buffer)
                         (hash-table-contains? %dired-buffers from)
                         (not (equal? from name))
                         (not (member from (map window-buffer (cdr (window-list))))))))
    (set! %dired-history
          (cons directory (delete directory %dired-history)))
    (switch-to-buffer name)
    ;; A buffer that was killed behind our back comes back empty and in
    ;; another mode; what was known about it is then no longer true.
    (unless (and (hash-table-contains? %dired-buffers name)
                 (eq? (major-mode) 'dired-mode))
      (hash-table-set!
       %dired-buffers name
       (%make-dired-state directory (vector) (vector) (make-hash-table)
                          (make-hash-table) #f (option 'dired-show-hidden) 'name))
      (dired-mode)
      (set-buffer-read-only! #t)
      (set-buffer-directory! directory)
      (enable-mode! 'hl-line-mode))
    (dired-refresh target)
    (when replacing
      (hash-table-delete! %dired-buffers from)
      (kill-buffer from))))

;; The editor comes here when a directory is visited as if it were a file.
(define (%visit-directory directory)
  (dired-open directory))

(define-major-mode dired-mode special-mode "Dired"
  "Major mode of the file manager: a listing of a directory, with keys that
act on the files. Start it with M-x dired.")

;; The rows are files that are pressed and carried, not text that point
;; is put in: the pointer is an arrow over them.
(add-hook! 'dired-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))

(define-command (dired)
  "Show a directory in the file manager."
  (dired-open (read-directory-name "Directory: ")))

;;; Moving about

;; Hands files to the program of the dired-open-program option.
(define (%dired-open-externally paths)
  (let ((program (option 'dired-open-program))
        (far (filter file-remote? paths)))
    (unless (null? far)
      (error (string-append
              (file-name-nondirectory (car far))
              " is on another host: copy it here"
              (let ((keys (command-keys 'dired-do-copy)))
                (if (null? keys) "" (string-append " with " (car keys))))
              " to open it with " program)))
    (for-each (lambda (path) (start-process program (list path))) paths)
    (message "Opened " (%dired-describe paths) " with " program)))

;; Visits a file that is no directory: in the editor if it is text, after
;; a question if it is large, and else with another program. The editor
;; reads a file in one go, and what is not text it could only show as
;; nonsense.
(define (%dired-visit path)
  (cond
   ;; What is in an archive is listed, by programs on the host of the
   ;; archive: runtime/lib/archive.scm.
   [(archive-file? path) (archive-open path)]
   ;; On another host, finding out what a file is and reading it are one
   ;; errand.
   [(file-remote? path) (%visit-remote path #f #t)]
   ;; A file whose bytes are not its text, such as an encrypted one, is
   ;; read by its handler.
   [(file-handler path) (find-file path)]
   ;; A picture is shown in a buffer, in a frame that draws pictures.
   [(and (file-viewer path) (frame-draws-images?)) (find-file path)]
   [(not (file-text? path)) (%dired-open-externally (list path))]
   [(file-large? path)
    (when (y-or-n? (string-append (file-name-nondirectory path) " is "
                                  (%dired-size (file-size path)) "; open it anyway?"))
      (find-file path #t))]
   [else (find-file path)]))

(define-command (dired-find-file)
  "Visit the file on this line. A directory is shown in the file manager,
and so is what is in an archive. Any other file that is not text is opened
with the program of the dired-open-program option."
  (let ((row (dired-row-at-point)))
    (if (eq? (dired-row-kind row) 'directory)
        (dired-open (dired-row-path row))
        (%dired-visit (dired-row-path row)))))

(define-command (dired-open-externally)
  "Open the marked files, or the file on this line, with another program.
That is the program of the dired-open-program option, whatever the files
are."
  (%dired-open-externally (dired-marked-files)))

(define-command (dired-find-file-other-window)
  "Visit the file on this line in another window."
  (let ((row (dired-row-at-point)))
    (if (eq? (dired-row-kind row) 'directory)
        (begin (select-other-window) (dired-open (dired-row-path row)))
        ;; What another program shows needs no window here.
        (let ((path (dired-row-path row)))
          (when (or (file-remote? path)
                    (archive-file? path)
                    (file-handler path)
                    (and (file-viewer path) (frame-draws-images?))
                    (file-text? path))
            (select-other-window))
          (%dired-visit path)))))

(define-command (dired-up-directory)
  "Show the directory that this one is in, with point on this one."
  (let* ((directory (dired-directory))
         (parent (file-name-directory directory)))
    (if parent
        (dired-open parent directory)
        (error "This is the top directory"))))

(define-command (dired-next-line)
  "Move to the next file."
  (let* ((state (dired-state))
         (index (%dired-row-index state))
         (next (if index (+ index 1) 0)))
    (when (< next (vector-length (dired-state-rows state)))
      (goto-char (vector-ref (dired-state-positions state) next)))))

(define-command (dired-previous-line)
  "Move to the previous file."
  (let* ((state (dired-state))
         (index (%dired-row-index state)))
    (when (and index (> index 0))
      (goto-char (vector-ref (dired-state-positions state) (- index 1))))))

(define-command (dired-revert)
  "Read the directory again, showing all of it."
  (%dired-set-filter! (dired-state) #f)
  (dired-refresh))

(define-command (dired-quit)
  "Leave the file manager."
  (let ((name (buffer-name)))
    (hash-table-delete! %dired-buffers name)
    (kill-buffer name)))

(define-command (dired-subtree-toggle)
  "Show the contents of the directory on this line under it, or hide them."
  (let* ((state (dired-state))
         (row (dired-row-at-point))
         (path (dired-row-path row)))
    (unless (eq? (dired-row-kind row) 'directory)
      (error "That is not a directory"))
    (if (hash-table-contains? (dired-state-expanded state) path)
        (hash-table-delete! (dired-state-expanded state) path)
        (hash-table-set! (dired-state-expanded state) path #t))
    (dired-refresh)))

(define-command (dired-narrow)
  "Show only the files whose names contain a text. g shows all again."
  (let ((text (read-string "Narrow to: ")))
    (%dired-set-filter! (dired-state) (if (string-null? text) #f text))
    (dired-refresh)))

(define-command (dired-toggle-hidden)
  "Show or hide the files whose names start with a dot."
  (let ((state (dired-state)))
    (%dired-set-hidden! state (not (dired-state-hidden? state)))
    (dired-refresh)))

(define-command (dired-sort-toggle)
  "List by name, then by time with the newest first, then by size."
  (let* ((state (dired-state))
         (next (case (dired-state-order state)
                 [(name) 'time]
                 [(time) 'size]
                 [else 'name])))
    (%dired-set-order! state next)
    (dired-refresh)
    (message "Sorted by " next)))

(define-command (dired-quick-access)
  "Go to one of the directories of the dired-quick-access option, by key."
  (let* ((entries (option 'dired-quick-access))
         (key (read-key
               (string-append
                "Go to: "
                (string-join
                 (map (lambda (entry)
                        (string-append "[" (car entry) "] " (caddr entry)))
                      entries)
                 "  "))))
         (entry (assoc key entries)))
    (if entry
        (dired-open (cadr entry))
        (error "No directory has that key"))))

(define-command (dired-history-jump)
  "Go to a directory that the file manager has shown before."
  (dired-open (completing-read "Directory: " %dired-history 'dired-history)))

(define-command (dired-copy-filename)
  "Put the names of the marked files, or of this one, on the kill ring."
  (let ((names (string-join (map file-name-nondirectory (dired-marked-files)) " ")))
    (kill-new names)
    (message names)))

;;; Marks

(define (%dired-set-mark! mark)
  (let* ((state (dired-state))
         (path (dired-file-at-point)))
    (if mark
        (hash-table-set! (dired-state-marks state) path mark)
        (hash-table-delete! (dired-state-marks state) path))
    (%dired-redraw)
    (dired-next-line)))

(define-command (dired-mark)
  "Mark the file on this line, for the commands that act on several."
  (%dired-set-mark! #\*))

(define-command (dired-unmark)
  "Take the mark or the flag off the file on this line."
  (%dired-set-mark! #f))

(define-command (dired-flag-file-deletion)
  "Flag the file on this line for deletion. dired-do-flagged-delete deletes
the flagged files."
  (%dired-set-mark! #\D))

(define-command (dired-unmark-all)
  "Take every mark and flag off."
  (hash-table-clear! (dired-state-marks (dired-state)))
  (%dired-redraw))

(define-command (dired-toggle-marks)
  "Mark the files that are not marked and unmark those that are."
  (let ((state (dired-state)))
    (for-each
     (lambda (row)
       (let ((path (dired-row-path row)))
         (if (hash-table-contains? (dired-state-marks state) path)
             (hash-table-delete! (dired-state-marks state) path)
             (hash-table-set! (dired-state-marks state) path #\*))))
     (vector->list (dired-state-rows state)))
    (%dired-redraw)))

;;; Acting on files

(define (%dired-describe paths)
  (if (null? (cdr paths))
      (file-name-nondirectory (car paths))
      (string-append (number->string (length paths)) " files")))

;; The name of a directory as a prompt offers it: short, with a slash at
;; its end.
(define (%dired-as-destination directory)
  (let ((short (abbreviate-file-name directory)))
    (if (string-suffix? "/" short) short (string-append short "/"))))

(define (%dired-clear-marks! paths)
  (let ((marks (dired-state-marks (dired-state))))
    (for-each (lambda (path) (hash-table-delete! marks path)) paths)))

(define (%dired-delete paths)
  (when (y-or-n? (string-append "Delete " (%dired-describe paths) "?"))
    (let ((failures
           (filter-map
            (lambda (path)
              (guard (e (#t (error-object-message e)))
                (when (file-remote? path)
                  (message "Deleting " (file-name-nondirectory path) "..."))
                (delete-file path)
                #f))
            paths)))
      (%dired-clear-marks! paths)
      (%dired-refresh-all)
      (if (null? failures)
          (message "Deleted " (%dired-describe paths))
          (error (car failures))))))

(define-command (dired-do-delete)
  "Delete the marked files, or the file on this line, after asking."
  (%dired-delete (dired-marked-files)))

(define-command (dired-do-flagged-delete)
  "Delete the files flagged for deletion, after asking."
  (let* ((state (dired-state))
         (flagged (filter (lambda (path)
                            (eqv? (hash-table-ref (dired-state-marks state) path) #\D))
                          (map dired-row-path (vector->list (dired-state-rows state))))))
    (if (null? flagged)
        (error "No files are flagged for deletion")
        (%dired-delete flagged))))

;; The directory of another window of the file manager, the other pane, or
;; else this one's.
(define (%dired-other-directory)
  (let loop ((windows (cdr (window-list))))
    (cond
      [(null? windows) (dired-directory)]
      [(hash-table-ref %dired-buffers (window-buffer (car windows)))
       => dired-state-directory]
      [else (loop (cdr windows))])))

;; Where each of some files goes, given what the user answered: into the
;; destination if that is a directory, else to that name. Returns pairs of
;; a file and its new full name.
(define (%dired-destinations paths answer)
  (let* ((destination (expand-file-name answer))
         (into? (or (string-suffix? "/" answer) (file-directory? destination))))
    (cond
      [into?
       (unless (file-directory? destination)
         (if (y-or-n? (string-append "Create the directory " answer "?"))
             (make-directory destination)
             (error "There is no such directory")))
       (map (lambda (path)
              (cons path (%dired-join destination (file-name-nondirectory path))))
            paths)]
      [(null? (cdr paths)) (list (cons (car paths) destination))]
      [else (error "Several files can only go into a directory")])))

;;; Transfers
;;;
;;; A copy or a move between hosts takes the time that the line gives it.
;;; It goes on while the editor is used, and the mode lines of the buffers
;;; that show where it comes from and goes to say how far it is.

;; A copy or move of some files that goes on: "Copying" or "Moving", the
;; pairs of a file and its new name, how many have arrived, the promise of
;; the one on its way, and whether the user has stopped it.
(define-record-type dired-transfer
  (%make-dired-transfer verb pairs arrived promise cancelled)
  dired-transfer?
  (verb dired-transfer-verb)
  (pairs dired-transfer-pairs)
  (arrived dired-transfer-arrived %dired-set-transfer-arrived!)
  (promise dired-transfer-promise %dired-set-transfer-promise!)
  (cancelled dired-transfer-cancelled? %dired-set-transfer-cancelled!))

;; The transfers that go on, oldest first.
(define %dired-transfers '())

;; Whether a timer is set that shows how far they are.
(define %dired-transfers-shown #f)

;; Whether a file goes from one host to another, which the editor does
;; itself and which may take long.
(define (%dired-crosses? pair)
  (not (or (%dired-here? (car pair) (cdr pair))
           (%dired-same-host? (car pair) (cdr pair)))))

;; What a transfer is of and where to, for telling several apart.
(define (%dired-transfer-name transfer)
  (let ((pairs (dired-transfer-pairs transfer)))
    (string-append (dired-transfer-verb transfer) " "
                   (%dired-describe (map car pairs)) " to "
                   (abbreviate-file-name (file-name-directory (cdar pairs))))))

;; How far a transfer is, for a mode line: "Copying big.iso 41%", or
;; "Copying 2/7 12.3M" where the size of what is on its way is not known,
;; as of a directory.
(define (%dired-transfer-text transfer)
  (let* ((pairs (dired-transfer-pairs transfer))
         (count (length pairs))
         (promise (dired-transfer-promise transfer))
         (progress (and promise (file-job-progress promise))))
    (string-append
     (dired-transfer-verb transfer) " "
     (if (= count 1)
         (file-name-nondirectory (caar pairs))
         (string-append
          (number->string (min count (+ 1 (dired-transfer-arrived transfer))))
          "/" (number->string count)))
     (cond
      [(not progress) ""]
      [(and (cadddr progress) (> (cadr progress) 0))
       (string-append
        " " (number->string (quotient (* 100 (car progress)) (cadr progress))) "%")]
      [else (string-append " " (%dired-size (car progress)))]))))

;; Whether a transfer takes files from or to a directory or below it.
(define (%dired-transfer-in? transfer directory)
  (let ((start (if (string-suffix? "/" directory)
                   directory
                   (string-append directory "/"))))
    (any (lambda (pair)
           (or (string-prefix? start (car pair)) (string-prefix? start (cdr pair))))
         (dired-transfer-pairs transfer))))

;; Writes how far the transfers are into the mode lines of the buffers
;; that show their directories.
(define (%dired-show-transfers!)
  (for-each
   (lambda (name)
     (when (member name (buffer-list))
       (let* ((directory (dired-state-directory (hash-table-ref %dired-buffers name)))
              (texts (map %dired-transfer-text
                          (filter (lambda (transfer)
                                    (%dired-transfer-in? transfer directory))
                                  %dired-transfers))))
         (with-current-buffer name
           (set-mode-line-text! (and (pair? texts) (string-join texts " · ")))))))
   (hash-table-keys %dired-buffers)))

;; Shows how far the transfers are, now and four times a second for as
;; long as there are any.
(define (%dired-watch-transfers!)
  (%dired-show-transfers!)
  (set! %dired-transfers-shown (pair? %dired-transfers))
  (when %dired-transfers-shown
    (run-after 250 %dired-watch-transfers!)))

;; Does one pair of a transfer and waits for it. What goes between hosts
;; is started so that it can be watched and stopped.
(define (%dired-transfer-one! transfer pair each)
  (if (%dired-crosses? pair)
      (let ((promise ((if (equal? (dired-transfer-verb transfer) "Moving")
                          start-move
                          start-copy)
                      (car pair) (cdr pair))))
        (%dired-set-transfer-promise! transfer promise)
        (let ((outcome (await promise)))
          (%dired-set-transfer-promise! transfer #f)
          (unless (car outcome) (error (cadr outcome)))))
      (each (car pair) (cdr pair))))

;; What is to be done once files have been moved or copied: the marks on
;; them go, in the buffer `from` that they were marked in, and the buffers
;; show what there is now.
(define (%dired-carried! pairs from)
  (when (member from (buffer-list))
    (with-current-buffer from (%dired-clear-marks! (map car pairs))))
  (%dired-refresh-all))

(define (%dired-files count)
  (string-append (number->string count) (if (= count 1) " file" " files")))

;; What to say when files have been moved or copied: `done` is "Copied" or
;; "Moved", and the pairs are those that were carried out. One file is
;; named, and so is its new name if that is another; several are counted,
;; as the prompt counted them, whatever they are. All of them went into
;; one directory.
(define (%dired-carried-message done pairs)
  (cond
   [(null? pairs) (string-append done " 0 files")]
   [(null? (cdr pairs))
    (let ((name (file-name-nondirectory (caar pairs)))
          (to (cdar pairs)))
      (string-append
       done " " name " to "
       (if (equal? (file-name-nondirectory to) name)
           (%dired-as-destination (file-name-directory to))
           (abbreviate-file-name to))))]
   [else
    (string-append done " " (%dired-files (length pairs)) " to "
                   (%dired-as-destination (file-name-directory (cdar pairs))))]))

;; Carries out pairs of which some go between hosts, while the editor is
;; used: see %dired-carry-out for the arguments.
(define (%dired-carry-across pairs replaced each done from)
  (let ((transfer (%make-dired-transfer (if (eq? each %dired-move) "Moving" "Copying")
                                        pairs 0 #f #f))
        (problem #f))
    (set! %dired-transfers (append %dired-transfers (list transfer)))
    (if %dired-transfers-shown
        (%dired-show-transfers!)
        (%dired-watch-transfers!))
    (guard (e (#t (set! problem (error-object-message e))))
      (for-each
       (lambda (pair)
         (unless (dired-transfer-cancelled? transfer)
           (when (member pair replaced) (delete-file (cdr pair)))
           (%dired-transfer-one! transfer pair each)
           (%dired-set-transfer-arrived! transfer
                                         (+ 1 (dired-transfer-arrived transfer)))))
       pairs))
    (set! %dired-transfers (remove (lambda (other) (eq? other transfer))
                                   %dired-transfers))
    (%dired-show-transfers!)
    (%dired-carried! pairs from)
    (let ((arrived (dired-transfer-arrived transfer)))
      (cond
       [(dired-transfer-cancelled? transfer)
        (message "Cancelled: " (string-downcase done) " " arrived " of "
                 (%dired-files (length pairs)))]
       [problem
        (message problem " (" (string-downcase done) " " arrived " of "
                 (%dired-files (length pairs)) ")")]
       [else (message (%dired-carried-message done pairs))]))))

;; Moves or copies files, given pairs of a file and its new full name,
;; with `transfer` doing each one. A file that is in the way is replaced
;; only after asking, and all that is asked first. `from` is the buffer
;; whose marks on the files go. If a file goes from one host to another,
;; this returns when the work has started: it goes on while the editor is
;; used, and dired-cancel-transfer stops it.
(define (%dired-carry-out pairs transfer done from)
  (let* ((replaced '())
         (wanted (filter
                  (lambda (pair)
                    (or (not (file-exists? (cdr pair)))
                        (and (y-or-n? (string-append (abbreviate-file-name (cdr pair))
                                                     " exists; replace it?"))
                             (begin (set! replaced (cons pair replaced)) #t))))
                  pairs)))
    (cond
     [(any %dired-crosses? wanted)
      (release-input!)
      (%dired-carry-across wanted replaced transfer done from)]
     [else
      (for-each (lambda (pair)
                  (when (member pair replaced) (delete-file (cdr pair)))
                  (transfer (car pair) (cdr pair)))
                wanted)
      (%dired-carried! pairs from)
      (message (%dired-carried-message done wanted))])))

(define-command (dired-cancel-transfer)
  "Stop a copy or a move between hosts that is going on. The files that
have arrived stay, the one on its way is not left half made, and nothing
that was to be moved is deleted. If several go on, asks which."
  (when (null? %dired-transfers)
    (error "Nothing is being copied or moved between hosts"))
  (let* ((names (map %dired-transfer-name %dired-transfers))
         (transfer
          (if (null? (cdr %dired-transfers))
              (car %dired-transfers)
              (let ((chosen (completing-read "Stop: " names)))
                (let loop ((names names) (transfers %dired-transfers))
                  (cond [(null? names) (error "There is no such transfer")]
                        [(equal? (car names) chosen) (car transfers)]
                        [else (loop (cdr names) (cdr transfers))])))))
         (promise (dired-transfer-promise transfer)))
    (%dired-set-transfer-cancelled! transfer #t)
    (when promise (cancel-file-job! promise))
    (message "Stopping: " (%dired-transfer-name transfer))))

;; How many of the places that files went to before are offered.
(define %dired-recent-destinations 5)

;; Where files may go, for a prompt to suggest besides `initial`, which it
;; starts with: the other panes, the places of the dired-quick-access
;; option, and where files went before. Each is a list of a directory and
;; a few words about it.
(define (%dired-suggested-destinations initial)
  (let ((seen (list initial (%dired-as-destination (dired-directory))))
        (found '()))
    (define (suggest! directory words)
      (let ((name (%dired-as-destination directory)))
        (unless (member name seen)
          (set! seen (cons name seen))
          (set! found (cons (list name words) found)))))
    (for-each
     (lambda (window)
       (let ((state (hash-table-ref %dired-buffers (window-buffer window))))
         (when state (suggest! (dired-state-directory state) "other pane"))))
     (cdr (window-list)))
    (for-each (lambda (entry) (suggest! (expand-file-name (cadr entry)) (caddr entry)))
              (option 'dired-quick-access))
    (let loop ((recent (history-entries 'dired-destination))
               (left %dired-recent-destinations))
      (when (and (pair? recent) (> left 0))
        (suggest! (car recent) "recent")
        (loop (cdr recent) (- left 1))))
    (reverse found)))

;; Copies or moves the marked files to where the user says, with `transfer`
;; doing each one: it gets a file and its new name.
(define (%dired-transfer verb done transfer)
  (let* ((paths (dired-marked-files))
         (from (buffer-name))
         (initial (%dired-as-destination (%dired-other-directory)))
         (answer (read-directory-name
                  (string-append verb " " (%dired-describe paths) " to: ")
                  initial
                  (%dired-suggested-destinations initial)))
         (pairs (%dired-destinations paths answer)))
    ;; A directory that files went into is offered the next time.
    (when (file-directory? (expand-file-name answer))
      (history-add! 'dired-destination (%dired-as-destination (expand-file-name answer))))
    (%dired-carry-out pairs transfer done from)))

;; Runs a program on the host of a file, the place, with file names as
;; that host knows them.
(define (%dired-run place program . arguments)
  (let ((result (run-process-in
                 (if (file-remote? place) (file-name-directory place) 'local)
                 program arguments)))
    (unless (eqv? (car result) 0)
      (error (string-append program ": " (string-trim (caddr result)))))))

;; cp and mv are for files that are both on this machine.
(define (%dired-here? . paths)
  (not (any file-remote? paths)))

;; Whether two files are on one other host, as one user: what a program
;; there can do between them need not travel through this machine.
(define (%dired-same-host? from to)
  (and (file-remote? from)
       (equal? (file-remote-prefix from) (file-remote-prefix to))))

(define (%dired-copy from to)
  (cond
   [(%dired-here? from to) (%dired-run from "cp" "-a" "-T" "--" from to)]
   [(%dired-same-host? from to)
    (message "Copying " (file-name-nondirectory from) "...")
    (when (file-exists? to)
      (error (string-append (file-name-nondirectory to) " exists already")))
    ;; The host's own cp, which may be one that knows less than ours: if
    ;; it made nothing, the editor copies.
    (guard (e ((not (file-exists? to)) (copy-file from to)))
      (%dired-run from "cp" "-a" "--" (file-local-name from) (file-local-name to)))]
   [else
    (message "Copying " (file-name-nondirectory from) "...")
    (copy-file from to)]))

(define (%dired-move from to)
  (cond
   [(%dired-here? from to)
    ;; Renaming is at once and cannot leave half a file; between file
    ;; systems it is not possible, and the files are moved instead.
    (guard (e (#t (%dired-run from "mv" "-T" "--" from to)))
      (rename-file from to))]
   [else
    (message "Moving " (file-name-nondirectory from) "...")
    (move-file from to)]))

(define-command (dired-do-copy)
  "Copy the marked files, or the file on this line. The other pane of the
file manager is offered as where to, and listed under it are the other
places that may be meant: more panes, the directories of the
dired-quick-access option, and where files went before. C-n or M-n and
RET takes one of them."
  (%dired-transfer "Copy" "Copied" %dired-copy))

(define-command (dired-do-rename)
  "Move or rename the marked files, or the file on this line. The other pane
of the file manager is offered as where to, with other places listed
under it as dired-do-copy lists them."
  (%dired-transfer "Move" "Moved" %dired-move))

(define-command (dired-create-directory)
  "Create a directory in this one."
  (let* ((name (read-string "Create directory: "))
         (path (expand-file-name name (dired-directory))))
    (when (string-null? name)
      (error "A directory needs a name"))
    (make-directory path)
    (%dired-refresh-all)
    ;; Of a/b/c, a is what shows here.
    (dired-refresh (expand-file-name (car (string-split name #\/)) (dired-directory)))))

;;; The pointer
;;;
;;; A press goes to a file, a second one opens it, and with Control or
;;; Shift held it marks. Dragging carries the file under the pointer, or
;;; the marked files if it is one of them, to the directory it is let go
;;; over: a directory in a listing, or the directory of a listing, in this
;;; window or another.

;; What is being dragged: a list of the files, the buffer they were taken
;; from and whether it is a single file that is no directory, from the
;; first movement until the button is let go.
(define %dired-drag #f)

;; The index of the row at a position of the current buffer, or #f.
(define (%dired-row-index-at state pos)
  (let ((index (- (line-number-at-pos pos) 2)))
    (and (>= index 0)
         (< index (vector-length (dired-state-rows state)))
         index)))

;; The directory that a part of the first line names, which shows the
;; directory of the listing: for a position in `~/src/amacs`, that is ~,
;; ~/src or ~/src/amacs. #f for positions that are not in a part.
(define (%dired-header-directory state pos)
  (let* ((text (abbreviate-file-name (dired-state-directory state)))
         (length (string-length text)))
    (and (< pos length)
         (let* ((end (or (string-search text "/" pos) length))
                ;; The bar after a part belongs to it; the first one of a
                ;; full name is the top directory.
                (end (if (and (= end pos) (> pos 0)) pos end)))
           (let ((directory (expand-file-name (if (= end 0) "/" (substring text 0 end)))))
             ;; The part that names a host stands for the top directory
             ;; there.
             (if (equal? directory (file-remote-prefix directory))
                 (string-append directory "/")
                 directory))))))

;; Shows the directory that the part of the first line under a position
;; names, with point on where one came from. Returns whether the position
;; is in the first line.
(define (%dired-follow-header pos)
  (let* ((state (dired-state))
         (from (dired-state-directory state))
         (to (and (= (line-number-at-pos pos) 1)
                  (%dired-header-directory state pos))))
    (when (and to (not (equal? (%dired-without-slash to) (%dired-without-slash from))))
      (let* ((to (%dired-without-slash to))
             (prefix (if (string-suffix? "/" to) to (string-append to "/")))
             (below (and (string-prefix? prefix from)
                         (car (string-split
                               (substring from (string-length prefix) (string-length from))
                               #\/)))))
        (if below
            (dired-open to (%dired-join to below))
            (dired-open to))))
    (= (line-number-at-pos pos) 1)))

;; Puts point on the file where the button was pressed. Returns whether
;; there is a file there.
(define (%dired-goto-press)
  (let* ((state (dired-state))
         (press (mouse-press-position))
         (index (and press (%dired-row-index-at state (cadr press)))))
    (deactivate-mark!)
    (when index
      (goto-char (vector-ref (dired-state-positions state) index)))
    index))

(define-command (dired-mouse-select)
  "Go to the file that the pointer is at. On the first line, which names
the directory, show the directory that the part under the pointer names."
  (set! %dired-drag #f)
  (let ((press (mouse-press-position)))
    (unless (and press (%dired-follow-header (cadr press)))
      (%dired-goto-press))))

(define-command (dired-mouse-open)
  "Visit the file that the pointer is at; a directory is shown in the file
manager."
  (when (%dired-goto-press)
    (dired-find-file)))

(define-command (dired-mouse-open-other-window)
  "Visit the file that the pointer is at in another window."
  (when (%dired-goto-press)
    (dired-find-file-other-window)))

(define-command (dired-mouse-toggle-mark)
  "Mark the file that the pointer is at, or take its mark off."
  (when (%dired-goto-press)
    (let ((marks (dired-state-marks (dired-state)))
          (path (dired-file-at-point)))
      (if (hash-table-contains? marks path)
          (hash-table-delete! marks path)
          (hash-table-set! marks path #\*))
      (%dired-redraw))))

(define-command (dired-mouse-mark-range)
  "Mark the files from the one that point is on to the one that the
pointer is at."
  (let* ((state (dired-state))
         (from (%dired-row-index state))
         (to (%dired-goto-press)))
    (when (and from to)
      (let loop ((index (min from to)))
        (when (<= index (max from to))
          (hash-table-set! (dired-state-marks state)
                           (dired-row-path (vector-ref (dired-state-rows state) index))
                           #\*)
          (loop (+ index 1))))
      (%dired-redraw))))

(define-command (dired-mouse-menu)
  "Show what can be done with the file that the pointer is at, or with the
marked files if it is one of them."
  (when (%dired-goto-press)
    (let ((choice (key-menu (%dired-describe (%dired-files-at-point))
                            '()
                            '(("o" "Open" dired-find-file)
                              ("O" "Open in another window" dired-find-file-other-window)
                              ("E" "Open with the system's program" dired-open-externally)
                              ("m" "Mark or unmark" dired-mouse-toggle-mark)
                              ("c" "Copy to..." dired-do-copy)
                              ("r" "Move or rename to..." dired-do-rename)
                              ("d" "Delete" dired-do-delete)
                              ("Z" "Compress or uncompress" dired-do-compress)
                              ("z" "Pack into an archive..." dired-do-compress-to)
                              ("w" "Copy the name" dired-copy-filename)
                              ("#" "Hash..." dired-do-hash)))))
      ((global-ref (car choice))))))

;; The marked files if the file at point is one of them, else that file:
;; what the pointer acts on.
(define (%dired-files-at-point)
  (let* ((path (dired-file-at-point))
         (marked (dired-marked-files)))
    (if (member path marked) marked (list path))))

(define (%dired-without-slash directory)
  ;; The slash of a top directory is all of its name, on any host.
  (if (and (> (string-length (file-local-name directory)) 1)
           (string-suffix? "/" directory))
      (substring directory 0 (- (string-length directory) 1))
      directory))

;; Where files would go if the button were let go now: a list of the
;; window that the pointer is in, the directory there (#f if the window
;; does not list one) and the index of the row of that directory (#f if
;; it is the directory of the listing).
(define (%dired-drop-target)
  (let ((at (mouse-position)))
    (and at
         (let* ((window (car at))
                (state (hash-table-ref %dired-buffers (window-buffer window))))
           (if (not state)
               (list window #f #f)
               (let* ((index (with-selected-window window
                               (%dired-row-index-at state (cadr at))))
                      (row (and index (vector-ref (dired-state-rows state) index))))
                 (cond
                  ;; The parts of the first line stand for the directories
                  ;; above this one.
                  [(with-selected-window window
                     (and (= (line-number-at-pos (cadr at)) 1)
                          (%dired-header-directory state (cadr at))))
                   => (lambda (directory) (list window directory #f))]
                  [(not row) (list window (dired-state-directory state) #f)]
                  [(eq? (dired-row-kind row) 'directory)
                   (list window (dired-row-path row) index)]
                  ;; A file stands for the directory it is in, which under
                  ;; an opened directory is not that of the listing.
                  [else
                   (list window
                         (%dired-without-slash (file-name-directory (dired-row-path row)))
                         #f)])))))))

;; The pairs of a file and its new full name for the files that a drop
;; into a directory would carry: not those that are there already, nor a
;; directory into itself or into what is within it.
(define (%dired-drop-pairs paths directory)
  (let ((directory (%dired-without-slash directory)))
    (filter-map
     (lambda (path)
       (and (not (equal? (%dired-without-slash (file-name-directory path)) directory))
            (not (equal? path directory))
            (not (string-prefix? (string-append path "/") directory))
            (cons path (%dired-join directory (file-name-nondirectory path)))))
     paths)))

(define (%dired-drop-verb)
  (if (memq 'control (mouse-modifiers)) "Copy" "Move"))

;; The line of the directory under the pointer shows where files would go.
(define (%dired-show-drop-row target)
  (when (and target (caddr target))
    (with-selected-window (car target)
      (goto-char (vector-ref (dired-state-positions (dired-state)) (caddr target))))))

(define-command (dired-mouse-drag)
  "Carry the file that the button was pressed on, or the marked files if
it is one of them, and say where they would go."
  (unless %dired-drag
    (when (%dired-goto-press)
      (let ((paths (%dired-files-at-point)))
        (set! %dired-drag
              (list paths (buffer-name)
                    ;; Whether it is one file that a window could show.
                    (and (null? (cdr paths))
                         (not (eq? (dired-row-kind (dired-row-at-point)) 'directory)))))
        ;; Out of the window, the files are another program's to take.
        ;; Those of another host have no name that it could use.
        (unless (any file-remote? paths)
          (set-drag-payload! 'files paths)))))
  (when %dired-drag
    (let* ((paths (car %dired-drag))
           (target (%dired-drop-target))
           (directory (and target (cadr target))))
      (%dired-show-drop-row target)
      ;; The pointer says what letting go here would do, as the echo
      ;; area does.
      (cond
       [(and directory (pair? (%dired-drop-pairs paths directory)))
        (set-pointer-shape! (if (memq 'control (mouse-modifiers)) 'copy 'grabbing))
        (message (%dired-drop-verb) " " (%dired-describe paths) " to "
                 (abbreviate-file-name directory) "/")]
       [(and target (not directory) (caddr %dired-drag))
        (set-pointer-shape! 'grabbing)
        (message "Open " (%dired-describe paths) " in that window")]
       [else
        (set-pointer-shape! 'no-drop)
        (message "Nowhere to put " (%dired-describe paths) " here")]))))

(define-command (dired-mouse-drop)
  "Move the files that were dragged to the directory that the pointer is
over, or copy them if Control is held. A file let go over a window that
shows something else is visited there."
  (let ((drag %dired-drag)
        (target (%dired-drop-target)))
    (set! %dired-drag #f)
    (when (and drag target)
      (let* ((paths (car drag))
             (directory (cadr target))
             (pairs (if directory (%dired-drop-pairs paths directory) '()))
             (copy? (memq 'control (mouse-modifiers))))
        (cond
         [(pair? pairs)
          (when (or (not (option 'dired-confirm-drop))
                    (y-or-n? (string-append
                              (%dired-drop-verb) " " (%dired-describe (map car pairs))
                              " to " (abbreviate-file-name directory) "/?")))
            (%dired-carry-out pairs
                              (if copy? %dired-copy %dired-move)
                              (if copy? "Copied" "Moved")
                              (cadr drag)))]
         [(and (not directory) (caddr drag))
          (select-window (car target))
          (%dired-visit (car paths))]
         [else (message "Nothing was moved")])))))

(define-command (dired-drag-out)
  "Forget the files that were being dragged: the pointer left the window
with them, and another program takes them from there."
  (set! %dired-drag #f)
  (message ""))

;; What a drag of files from another program shows while it is over a
;; listing: where they would be copied to, as a drag within one does.
(define-command (dired-drop-hover)
  "Show where files that another program drags would be copied to: the
directory under the pointer."
  (let* ((target (%dired-drop-target))
         (directory (and target (cadr target))))
    (%dired-show-drop-row target)
    (if directory
        (message "Copy to " (abbreviate-file-name directory) "/")
        (message "Nowhere to copy to here"))))

;; Files that another program drops are copied into the directory under
;; the pointer, after the question that moving them would get.
(define-command (dired-drop-files)
  "Copy the files that another program dropped into the directory that
they were dropped over; a drop over a file goes to the directory it is in."
  (let* ((paths (last-drop))
         (target (%dired-drop-target))
         (directory (and target (cadr target)))
         (pairs (if directory (%dired-drop-pairs paths directory) '())))
    (cond
     [(null? pairs) (message "Nothing was copied")]
     [(or (not (option 'dired-confirm-drop))
          (y-or-n? (string-append "Copy " (%dired-describe (map car pairs))
                                  " to " (abbreviate-file-name directory) "/?")))
      (%dired-carry-out pairs %dired-copy "Copied" (buffer-name))])))

;;; Keys

(for-each
 (lambda (binding) (define-key 'dired-mode (car binding) (cadr binding)))
 '(("RET" dired-find-file) ("f" dired-find-file) ("e" dired-find-file)
   ("o" dired-find-file-other-window) ("E" dired-open-externally)
   ("^" dired-up-directory) ("DEL" dired-up-directory)
   ("n" dired-next-line) ("p" dired-previous-line) ("SPC" dired-next-line)
   ("<down>" dired-next-line) ("<up>" dired-previous-line)
   ("C-n" dired-next-line) ("C-p" dired-previous-line)
   ("g" dired-revert) ("q" dired-quit)
   ("TAB" dired-subtree-toggle) ("/" dired-narrow)
   ("." dired-toggle-hidden) ("s" dired-sort-toggle)
   ("b" dired-quick-access) ("r" dired-history-jump) ("w" dired-copy-filename)
   ("m" dired-mark) ("u" dired-unmark) ("U" dired-unmark-all)
   ("t" dired-toggle-marks) ("d" dired-flag-file-deletion)
   ("x" dired-do-flagged-delete) ("D" dired-do-delete)
   ("C" dired-do-copy) ("R" dired-do-rename) ("+" dired-create-directory)
   ("C-c C-k" dired-cancel-transfer)))

(for-each
 (lambda (binding) (define-key 'dired-mode (car binding) (cadr binding)))
 '(("<mouse-1>" dired-mouse-select) ("<triple-mouse-1>" dired-mouse-select)
   ("<double-mouse-1>" dired-mouse-open)
   ("<mouse-2>" dired-mouse-open-other-window)
   ("C-<mouse-1>" dired-mouse-toggle-mark) ("S-<mouse-1>" dired-mouse-mark-range)
   ("<mouse-3>" dired-mouse-menu) ("<mouse-8>" dired-up-directory)
   ("<motion-mouse-1>" dired-mouse-drag) ("<drag-mouse-1>" dired-mouse-drop)
   ("<drop>" dired-drop-files) ("<drop-hover>" dired-drop-hover)
   ("<drag-out>" dired-drag-out)))

(define-command (dired-jump)
  "Show the directory of this buffer's file, with point on the file. In
the file manager, show the directory above. A buffer without a file has its
working directory shown."
  (cond
   [(hash-table-contains? %dired-buffers (buffer-name)) (dired-up-directory)]
   [(buffer-file-name)
    => (lambda (file) (dired-open (file-name-directory file) file))]
   [else (dired-open (working-directory))]))

(global-set-key "C-x d" 'dired)
(global-set-key "C-x C-j" 'dired-jump)

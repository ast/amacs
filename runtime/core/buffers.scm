;;; Working in buffers and windows, and waiting.

(define (%call-in-buffer name thunk)
  (let ((previous (buffer-name)))
    (if (equal? name previous)
        (thunk)
        (begin
          (%set-buffer name)
          (unwind-protect (thunk) (%set-buffer previous))))))

(define (set-buffer-name! name #:optional buffer)
  "Gives a buffer, the current one or the named one of the optional
argument, another name, and runs rename-buffer-hook with the old name and
the new before it returns. It is an error if another buffer has the name."
  (let ((old (if buffer (%set-buffer-name! name buffer) (%set-buffer-name! name))))
    (unless (equal? old name)
      (run-hooks 'rename-buffer-hook old name))))

(define (move-buffer-key! table old new)
  "Moves what a hash table keeps under the old name of a buffer to its new
name, for a function on rename-buffer-hook that keeps state by the names of
buffers. Nothing is done if the table has nothing under the old name."
  (when (hash-table-contains? table old)
    (hash-table-set! table new (hash-table-ref table old))
    (hash-table-delete! table old)))

(define-syntax with-current-buffer
  (syntax-rules ()
    [(_ buffer body ...)
     (%call-in-buffer buffer (lambda () body ...))]))

(set-documentation! 'with-current-buffer
  "(with-current-buffer name body ...)
Runs the body with the named buffer as the current one, and returns what
it returns. The buffer's own point is used, and is left where the body
puts it.")

(define (%call-in-window window thunk)
  ;; The window may be in another frame: that frame gets its own selected
  ;; window back too. A window that the body closed is not selected again.
  (let ((previous (selected-window))
        (theirs (frame-selected-window window)))
    (select-window window)
    (unwind-protect
     (thunk)
     (begin
       (when (and (not (equal? theirs previous)) (window-live? theirs))
         (select-window theirs))
       (when (window-live? previous)
         (select-window previous))))))

(define-syntax with-selected-window
  (syntax-rules ()
    [(_ window body ...)
     (%call-in-window window (lambda () body ...))]))

(set-documentation! 'with-selected-window
  "(with-selected-window window body ...)
Runs the body with a window selected, and so its buffer current, and
selects the window that was selected before again. The window may be one
of another frame.")

(define-syntax save-excursion
  (syntax-rules ()
    [(_ body ...)
     (let ((buffer (buffer-name)) (saved (point)))
       (unwind-protect
        (begin body ...)
        (when (member buffer (buffer-list))
          (with-current-buffer buffer
            (goto-char (min saved (point-max)))))))]))

(set-documentation! 'save-excursion
  "(save-excursion body ...)
Runs the body and puts point back where it was. The place is remembered
as a position, so text the body inserts before it moves it.")

(define-syntax save-restriction
  (syntax-rules ()
    [(_ body ...)
     (let* ((buffer (buffer-name)) (kept (%save-restriction)))
       (unwind-protect
        (begin body ...)
        (when (member buffer (buffer-list))
          (%restore-restriction buffer kept))))]))

(set-documentation! 'save-restriction
  "(save-restriction body ...)
Runs the body and puts back the narrowing of the current buffer as it
was: narrowed to the same part, which follows what the body inserts and
deletes, or not narrowed. The body may widen or narrow as it likes.")

(define (read-key #:optional (prompt ""))
  "Waits for a key and returns it as a string such as \"a\", \"C-x\" or
\"RET\". The optional argument is shown in the echo area meanwhile. C-g
abandons the running command."
  (await (%read-key prompt)))

(define (open-input-file name)
  "A port that reads the text of a file, which is read whole now. The name
is one of the editor's, as `read-file` takes it: relative to the working
directory, with a leading ~ as the home directory."
  (open-input-string (read-file name)))

(define (open-binary-input-file name)
  "A port that reads the bytes of a file of this machine, which is read
whole now. The name is relative to the working directory, and a leading ~
is the home directory."
  (%open-binary-input-file (expand-file-name name)))

(define (read-char . prompt-or-port)
  "With a prompt, a string: waits for a key that stands for a char and
returns the char; any other key is an error. With a port, or with nothing
for the current input port: the next char of the port, as in any Scheme."
  (if (or (null? prompt-or-port) (port? (car prompt-or-port)))
      (apply %port-read-char prompt-or-port)
      (let ((key (read-key (car prompt-or-port))))
        (cond [(equal? key "SPC") #\space]
              [(= (string-length key) 1) (string-ref key 0)]
              [else (error "That is not a character:" key)]))))

;; Files that take a while to read
;;
;; A file on another host, whose name is tramp's, /ssh:user@host:/path,
;; takes the time that the way there takes to read and to write, so both
;; happen in the background and are waited for here, while the editor goes
;; on working. A large file of this machine is read the same way.

;; The editor comes here to visit such a file. With `ask?`, a person asked
;; for it at a prompt: what they type meanwhile waits for the file, and a
;; file above large-file-threshold is asked about, which is else an error
;; unless `anyway`. With a fourth argument that is not #f, what is typed
;; waits too, without the question.
(define (%visit-remote path anyway ask? #:optional hold?)
  (message "Reading " path "...")
  (let* ((found (await (%fetch-file path anyway (or ask? hold?))))
         (what (car found)))
    (cond ((eq? what 'buffer)
           (switch-to-buffer (cadr found))
           (message (or (caddr found) "")))
          ((eq? what 'directory)
           (message "")
           (%visit-directory (cadr found)))
          ((and (eq? what 'large) ask?)
           (if (y-or-n? (string-append (cadr found) "; open it anyway?"))
               (%visit-remote path #t #t)
               (message "")))
          ((eq? what 'large)
           (error (string-append (cadr found) ", above large-file-threshold")))
          (else (error (cadr found))))))

(define (find-file name #:optional anyway)
  "Visits a file in the selected window. A file that is not text is an
error, and so is one above the size of the large-file-threshold option,
unless the second argument is given and not #f. A file on another host,
named as tramp names it, /ssh:user@host:/path, is read while the editor
goes on working, and so is a file of some megabytes; either is there when
this returns."
  (cond
   [(or (file-remote? name) (%file-read-in-background? name))
    (%visit-remote (expand-file-name name) anyway #f)]
   ;; A directory is one whatever its name ends in.
   [(file-directory? name) (%find-file name anyway)]
   [(or (file-handler name) (file-viewer name))
    (%visit-handled (expand-file-name name))]
   [else (%find-file name anyway)]))

;; The editor comes here to visit a file that is shown later, where it
;; has something to do in the buffer after that, as going to a place.
(define (%visit-then path)
  (find-file path)
  (%after-visit path))

;;; Files whose bytes are not their text

;; What says which files a handler or a viewer is for is a key: the end of
;; a name, such as ".gpg", or a media type, such as "image/png", which is
;; what the start of the file says that it is (`file-type`). What a file
;; holds says more than what it is called, so a type is looked for first.

;; A media type has a slash and starts with neither a dot nor a slash, as
;; the end of a name with a directory in it may: "/vault.age".
(define (%media-type-key? key)
  (and (string-search key "/")
       (not (string-prefix? "." key))
       (not (string-prefix? "/" key))))

;; The media type of a file that is there, if any key of the entries is
;; one: else the file need not be looked at.
(define (%file-type-for entries name)
  (and (find (lambda (entry) (%media-type-key? (car entry))) entries)
       (guard (e (#t #f))
         (and (file-exists? name)
              (not (file-directory? name))
              (file-type name)))))

;; The entry for a file among lists that start with a key.
(define (%file-entry entries name)
  (let ((type (%file-type-for entries name)))
    (or (and type
             (find (lambda (entry) (string=? (car entry) type)) entries))
        (find (lambda (entry)
                (and (not (%media-type-key? (car entry)))
                     (string-suffix? (car entry) name)))
              entries))))

;; Lists of a key, the procedure that reads, the one that writes, and
;; whether the text is a secret.
(define %file-handlers '())

(define (define-file-handler key visit save #:optional secret?)
  "Makes procedures read and write files whose bytes are not their text.
The key says which files: the end of their names, such as \".gpg\", or
their media type, such as \"application/gzip\", which is what `file-type`
says of a file from its start, whatever its name. Only a file that is
there has a type, so a handler that is to make new files needs the end of
a name. `visit` is called with the name of a file and returns its text,
and `save` is called with the name and the text and writes the file; both
may wait for a program. Such a file is visited, saved and read again as
any other. With a fourth argument that is not #f, the text is a secret:
the buffer has the buffer-secret option set from the start. A file on
another host is not handled.

A handler can keep a note with the buffer, of what it found out when it
read the file and needs when it writes it: `visit` then returns a pair of
the text and the note, which is any value, and a `save` that takes a third
argument gets the note there and returns the note from then on. The note
is #f for a new file and for a buffer that is written to a file that it
did not visit. It is gone with the buffer; `file-handler-note` reads it."
  (set! %file-handlers
        (cons (list key visit save (and secret? #t))
              (filter (lambda (handler) (not (equal? (car handler) key)))
                      %file-handlers)))
  (%tell-file-keys!))

;; Lists of a key and the procedure that shows the file.
(define %file-viewers '())

;; The editor hands the files of handlers and of viewers to Scheme.
(define (%tell-file-keys!)
  (%set-file-handler-keys! (map car %file-handlers) (map car %file-viewers)))

(define (define-file-viewer key show)
  "Makes a procedure show files that are no text and that the editor can
show all the same. The key says which files: their media type, such as
\"image/png\", which is what `file-type` says of a file from its start,
whatever its name, or the end of their names, such as \".png\". `show` is
called with the name of a file when the file is visited, and shows it in a
buffer of its own, which does not visit the file. A name with no file yet
is a new file, whatever it ends in, and a file on another host is not
shown so."
  (set! %file-viewers
        (cons (list key show)
              (filter (lambda (viewer) (not (equal? (car viewer) key)))
                      %file-viewers)))
  (%tell-file-keys!))

(define (file-viewer name)
  "The viewer of a file: a list of its key, which is a media type or the
end of a name, and the procedure that shows the file. What the start of
the file says that it is decides before its name does. #f for a file that
has none."
  (and (not (file-remote? name))
       (file-exists? name)
       (not (file-directory? name))
       (%file-entry %file-viewers name)))

(define (file-handler name)
  "The handler of a file: a list of its key, which is a media type or the
end of a name, the procedure that reads, the one that writes, and whether
the text is a secret. What the start of the file says that it is decides
before its name does. #f for a file that the editor reads itself."
  (and (not (file-remote? name))
       (%file-entry %file-handlers name)))

;; The note of a handler is kept in the buffer with the name of the file
;; that it is about: a buffer that is given another file has none for it.
(define-option 'file-handler-note #f
  "What the handler of the buffer's file keeps with the buffer: a list of
the name of the file and the note. Read with `file-handler-note`, and set
by what the procedures of `define-file-handler` return.")

(define (file-handler-note)
  "The note that the handler of the current buffer's file keeps with the
buffer, or #f if it keeps none: see `define-file-handler`."
  (let ((kept (option 'file-handler-note)))
    (and (pair? kept)
         (equal? (car kept) (buffer-file-name))
         (cadr kept))))

;; What the visit of a handler returned: the text, and the note.
(define (%handled-text read) (if (pair? read) (car read) read))
(define (%handled-note read) (and (pair? read) (cdr read)))

;; Whether the save of a handler is one that takes the note.
(define (%save-takes-note? save)
  (let ((arity (procedure-arity save)))
    (and (<= (car arity) 3)
         (or (not (cdr arity)) (>= (cdr arity) 3)))))

;; A name without the suffix that a handler goes by, if it ends in one:
;; the mode of notes.md.gpg is that of notes.md.
(define (%name-without-handler-suffix path)
  (let ((entry (find (lambda (entry)
                       (and (not (%media-type-key? (car entry)))
                            (string-suffix? (car entry) path)))
                     %file-handlers)))
    (if entry
        (substring path 0 (- (string-length path) (string-length (car entry))))
        path)))

;; The editor comes here to visit a file that has a handler or a viewer.
;; A file that is not there yet gives an empty buffer, as any new file
;; does. The mode is the one that the name asks for, without the suffix
;; of a handler if it ends in one.
(define (%visit-handled path)
  (let ((visiting (%buffer-visiting path))
        (handler (file-handler path)))
    (cond
     [visiting (switch-to-buffer visiting)]
     [handler
      (let* ((new? (not (file-exists? path)))
             (read (if new? "" ((cadr handler) path)))
             (buffer (%adopt-text! path (%handled-text read) (list-ref handler 3))))
        (switch-to-buffer buffer)
        (set-local! 'file-handler-note (list path (%handled-note read)))
        (when (eq? (major-mode) 'fundamental-mode)
          (let ((mode (auto-mode (%name-without-handler-suffix path)
                                 (%buffer-first-line))))
            (when mode (call-command mode))))
        (when new? (message "(New file)")))]
     [(file-viewer path) => (lambda (viewer) ((cadr viewer) path))]
     ;; The editor goes by the name that was asked for, and this is the
     ;; name of the file that it leads to.
     [else (error (string-append (file-name-nondirectory path)
                                 " has no handler under this name"))])))

;; The name of the buffer that visits a file, or #f.
(define (%buffer-visiting path)
  (find (lambda (buffer) (equal? (buffer-file-name buffer) path))
        (buffer-list)))

;; The editor comes here to save a buffer to a file that has a handler.
;; The text is taken while the buffer is current, and written while the
;; editor goes on working: the buffer may have another name by the time
;; that the file is written, or be gone.
(define (%save-handled buffer path kill?)
  (let* ((handler (or (file-handler path)
                      (error (string-append (file-name-nondirectory path)
                                            " has no handler to write it"))))
         (problem #f)
         (taken (%call-in-buffer
                 buffer
                 (lambda ()
                   (set! problem
                         (guard (e (#t (if (error-object? e)
                                           (error-object->string e)
                                           (write->string e))))
                           (run-hooks 'before-save-hook)
                           #f))
                   ;; The note is about the file that the buffer was read
                   ;; from, and not about another that it is written to.
                   (let ((kept (option 'file-handler-note)))
                     (list (buffer-tick)
                           (buffer-string)
                           (and (pair? kept) (equal? (car kept) path) (cadr kept)))))))
         (save (caddr handler))
         (notes? (%save-takes-note? save))
         (note (if notes?
                   (save path (cadr taken) (caddr taken))
                   (save path (cadr taken)))))
    (let ((buffer (if (member buffer (buffer-list)) buffer (%buffer-visiting path))))
      (when buffer
        (%call-in-buffer
         buffer
         (lambda ()
           (%mark-written! path (car taken))
           (when (and notes? (equal? (buffer-file-name) path))
             (set-local! 'file-handler-note (list path note)))))
        (when kill? (kill-buffer buffer))))
    (when problem
      (message "Saved, but before-save-hook failed: " problem))))

;; The editor comes here to read a file that has a handler again.
(define (%revert-handled buffer)
  (let* ((path (%call-in-buffer buffer buffer-file-name))
         (handler (and path (file-handler path))))
    (when handler
      (let ((read ((cadr handler) path)))
        (%adopt-text! path (%handled-text read) (list-ref handler 3))
        (when (member buffer (buffer-list))
          (%call-in-buffer
           buffer
           (lambda ()
             (set-local! 'file-handler-note (list path (%handled-note read))))))))))

;; Does work on files in the background and waits for it: see
;; %start-file-job. Returns what the work gives, or nothing.
(define (%file-job . what)
  (let ((outcome (await (apply %start-file-job what))))
    (cond ((not (car outcome)) (error (cadr outcome)))
          ((pair? (cdr outcome)) (cadr outcome)))))

(define (directory-entries directory)
  "What a directory holds, in order of name: for each entry a list of its
name, 'directory or 'file (a link counts as what it leads to), its size in
bytes, when it was last changed in seconds since 1970, what it links to if
it is a link (else #f), and whether it can be run as a program. A directory
on another host is read while the editor goes on working."
  (if (file-remote? directory)
      (%file-job 'list directory)
      (%directory-entries directory)))

(define (delete-file name)
  "Deletes a file or a link. A directory is deleted with everything in it.
On another host that is done while the editor goes on working, and is done
when this returns."
  (if (file-remote? name)
      (%file-job 'delete name)
      (%delete-file name)))

(define (rename-file from to)
  "Gives a file or directory another name, which can be in another
directory on the same file system, and on the same host. It is an error if
something has the new name already. See move-file for what goes anywhere."
  (if (or (file-remote? from) (file-remote? to))
      (%file-job 'rename from to)
      (%rename-file from to)))

(define (copy-file from to)
  "Copies a file to a new name, on this machine or on another host: a
directory with everything in it, a link as a link, with permissions and
times. The editor goes on working meanwhile. It is an error if something
has the new name already."
  (%file-job 'copy from to))

(define (move-file from to)
  "Moves a file or directory to a new name: by renaming it where that can
be, and else, as between hosts, by copying it and then deleting it. The
editor goes on working meanwhile. It is an error if something has the new
name already."
  (%file-job 'move from to))

(define (start-copy from to)
  "Starts copying a file as copy-file does and returns at once, with a
promise for when it is done. (await promise) gives a list: #t, or #f and
what went wrong. Meanwhile (file-job-progress promise) says how far it is
and (cancel-file-job! promise) stops it."
  (%start-file-job 'copy from to))

(define (start-move from to)
  "Starts moving a file as move-file does and returns at once, with a
promise as start-copy gives."
  (%start-file-job 'move from to))

(define (file-job-progress promise)
  "How far a copy or a move has come that start-copy or start-move began:
a list of the bytes copied, the bytes of the files found so far, the
number of files that are whole, and whether the bytes found are all there
is: #t for one file, and #f for a directory, of which more is found as it
is read. #f once the work is done."
  (%file-job-progress promise))

(define (cancel-file-job! promise)
  "Stops a copy or a move that start-copy or start-move began. The files
that are whole stay, the one it was at is not left half made, and a move
deletes nothing of the original. The promise then gives #f and
\"cancelled\" in what went wrong. Returns whether the work was going on."
  (%cancel-file-job! promise))

(define (sleep-for milliseconds)
  "Waits, while the editor goes on working."
  (await (%timer milliseconds)))

(define (%reach-host directory)
  ;; Makes the connection to the host of a directory, if there is none, so
  ;; that a program can be run there with nothing to ask: ssh goes through
  ;; the connection that is there. What is asked on the way, a password
  ;; say, is asked as for a file.
  (when (and (string? directory) (file-remote? directory) (not (file-connected? directory)))
    (%file-job 'directory directory)))

(define (run-process program arguments #:optional input environment)
  "Runs a program with a list of arguments, in the working directory and
with the environment of the project, and waits for it while the editor
goes on working. Where the working directory is on another host, the
program runs there, through ssh or the other methods of its name, and the
environment of the project here is not taken along; a program that works
on what is on this machine is run with run-process-in and 'local. The
first optional argument is text for its standard input. The second is
environment variables to set for it, as a list of lists of a name and a
value. Returns a list of the exit status, what it wrote to standard output
and what it wrote to standard error. The status is #f if the program could
not be run."
  (run-process-in #f program arguments input environment))

(define (run-process-in directory program arguments #:optional input environment)
  "Runs a program as run-process does, in a directory that is given: on
the host of that directory, whatever the current buffer is. With the
symbol local for the directory, the program runs on this machine also
where the working directory is on another host: in the working directory
if it is here, and else where the editor was started. That is for programs
that work on what is here, as gpg does with the keys of the user and curl
with files of this machine. #f for the directory is the working
directory."
  (%reach-host (or directory (working-directory)))
  (await (%run-process program arguments
                       (or input "")
                       (or environment '())
                       directory)))

(define (process-lines program . arguments)
  "Runs a program with arguments and returns the lines it wrote. It is an
error if the program fails."
  (let ((result (run-process program arguments)))
    (if (eqv? (car result) 0)
        (let ((lines (string-split (cadr result) #\newline)))
          ;; What ends with a newline has no line after it.
          (if (and (pair? lines) (equal? (last lines) ""))
              (reverse (cdr (reverse lines)))
              lines))
        (error (string-append program " failed: " (string-trim (caddr result)))))))

(define-command (scratch-buffer)
  "Switch to the *scratch* buffer, making it anew if it was killed."
  (switch-to-buffer "*scratch*"))

;; Loading this file again empties the lists of handlers and viewers, and
;; the editor is told, so that it does not hand over files that nothing
;; here takes. The files that define them are then loaded again.
(%tell-file-keys!)

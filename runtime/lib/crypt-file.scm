;;; Encrypted files, visited and saved as any file: C-x C-f on a file
;;; whose name ends in .gpg, .asc or .age, or that holds what age or gpg
;;; wrote whatever its name, shows its plain text, and C-x C-s encrypts the
;;; text again. The buffer is a secret one: nothing of it is written but
;;; the encrypted file. runtime/lib/crypt.scm does the work.
;;;
;;; A file with such a name that holds plain text is shown and saved as it
;;; is: `agenix -e` and its like decrypt a file themselves, run the editor
;;; on the plain text under the same name, and encrypt what it leaves.
;;;
;;; Who a file is written for is found by the finders, in turn:
;;; `define-crypt-recipient-finder` adds one, as runtime/lib/agenix.scm
;;; does for the rules of agenix.

(define-option 'crypt-plain-directories '("/tmp" "/dev/shm")
  "Directories where a new file with the name of an encrypted one may be
meant to hold plain text: a program that encrypts by itself, such as
agenix, runs the editor on a file that it made in such a place. Before a
new file in one of them, or under one, is saved the first time, the user
is asked whether it is to be plain, unless something says who the file is
for, as a .gpg-id file does. The directory of the TMPDIR variable
is always one of them. With the empty list nothing is asked, and new files
are encrypted there as anywhere.")

;;; Who a file is for

;; Lists of a name and a procedure, in the order that they are asked.
(define %crypt-recipient-finders '())

(define (define-crypt-recipient-finder name find)
  "Adds a way to find out who an encrypted file is written for. `find`
gets the name of the file and the name of its backend, gpg or age, and
returns the recipients as crypt-encrypt takes them, or #f if it knows
nothing of the file. The finders are asked in the order that they were
defined, and the first that answers decides. One that is defined again
keeps its place."
  (set! %crypt-recipient-finders
        (if (assq name %crypt-recipient-finders)
            (map (lambda (finder)
                   (if (eq? (car finder) name) (list name find) finder))
                 %crypt-recipient-finders)
            (append %crypt-recipient-finders (list (list name find))))))

(define (crypt-recipient-finders)
  "The names of the ways there are to find out who an encrypted file is
for, in the order that they are asked: see define-crypt-recipient-finder."
  (map car %crypt-recipient-finders))

(define (file-above directory name)
  "The nearest file of a name in a directory or in one above it, as a full
name, or #f if there is none."
  (let loop ((directory directory))
    (let ((candidate (expand-file-name name directory))
          (above (file-name-directory directory)))
      (cond
       [(file-exists? candidate) candidate]
       [(or (not above) (equal? above directory) (string-null? above)) #f]
       [else (loop above)]))))

;; The lines of a file that name somebody: not the empty ones, and not
;; those that start with #.
(define (%crypt-recipient-lines file)
  (filter (lambda (line) (not (or (string-null? line) (string-prefix? "#" line))))
          (map string-trim (string-split (read-file file) #\newline))))

;; The password store's convention: a file in the directory or above it
;; lists who the files are for, .gpg-id or what the backend says.
(define-crypt-recipient-finder 'directory
  (lambda (file backend)
    (let* ((name (crypt-backend-ref backend #:recipients-file))
           (list-file (and name (file-above (file-name-directory file) name)))
           (read (or (crypt-backend-ref backend #:read-recipients)
                     %crypt-recipient-lines)))
      (and list-file (read list-file)))))

;; What the first finder that knows of a file says, or #f.
(define (%crypt-found-recipients path backend)
  (let loop ((finders %crypt-recipient-finders))
    (and (pair? finders)
         (or ((cadr (car finders)) path backend)
             (loop (cdr finders))))))

;; Asks who a new file is for.
(define (%crypt-ask-recipients path backend)
  (let ((ask (crypt-backend-ref backend #:ask)))
    (if ask
        (ask path)
        (list (read-string
               (string-append "Encrypt " (file-name-nondirectory path) " to: "))))))

(define (crypt-file-recipients path #:optional had)
  "Who an encrypted file is written for when it is saved, as crypt-encrypt
takes them. The finders of define-crypt-recipient-finder are asked first:
a file named .gpg-id, or .age-recipients for age, in the file's directory
or one above it decides, a name on each line, as in the password store,
and then the rules of agenix. Without an answer, they are those that the
file had: the optional argument if it is not #f, and else what the file
says if it is there. A new file with none of this is asked about."
  (let* ((path (expand-file-name path))
         (backend (or (crypt-backend path)
                      (error (string-append (file-name-nondirectory path)
                                            " is not an encrypted file by its name")))))
    (or (%crypt-found-recipients path backend)
        had
        (and (file-exists? path)
             (crypt-encrypted? path)
             (crypt-recipients path))
        (%crypt-ask-recipients path backend))))

;;; Reading and writing

;; The note that is kept with a buffer: (plain) for a file that held plain
;; text when it was read, and (encrypted recipients) for one that was
;; decrypted, with who it was for, or #f where the file did not say.

(define (%crypt-file-visit path)
  (cond
   [(crypt-encrypted? path)
    (let ((text (crypt-decrypt path)))
      (cons text (list 'encrypted (crypt-recipients path))))]
   [else
    ;; As crypt-decrypt does: the text is as much of a secret.
    (keep-from-program! "what is to be encrypted")
    (let ((text (read-file path)))
      (message (file-name-nondirectory path)
               " is not encrypted: it is read and saved as it is")
      (cons text '(plain)))]))

;; Whether a file is in a directory where a new file may be meant to be
;; plain, or under one.
(define (%crypt-plain-place? path)
  (let ((given (option 'crypt-plain-directories))
        (temporary (getenv "TMPDIR")))
    (and (pair? given)
         (any (lambda (directory)
                (let ((directory (expand-file-name directory)))
                  (string-prefix?
                   (if (string-suffix? "/" directory)
                       directory
                       (string-append directory "/"))
                   path)))
              (if (and temporary (not (string-null? temporary)))
                  (cons temporary given)
                  given)))))

;; Whether a file that no note is kept of is to be written as plain text:
;; a new one in such a place that nothing says who to encrypt for, if the
;; user says so.
(define (%crypt-plain-wanted? path)
  (and (not (file-exists? path))
       (%crypt-plain-place? path)
       (not (%crypt-found-recipients path (crypt-backend path)))
       (y-or-n? (string-append
                 (file-name-nondirectory path)
                 " is new. Save it as plain text, for a program that encrypts it?"))))

;; As the encrypted files are written: whole or not at all, and with the
;; permissions that the file had.
(define (%crypt-write-plain path text)
  (crypt-write-through path (lambda (temporary) (write-file temporary text))))

(define (%crypt-file-save path text note)
  (cond
   [(if note (eq? (car note) 'plain) (%crypt-plain-wanted? path))
    (%crypt-write-plain path text)
    '(plain)]
   [else
    (let ((recipients (crypt-file-recipients path (and note (cadr note)))))
      (crypt-encrypt text recipients path)
      (list 'encrypted recipients))]))

;; The files of every backend, by the ends of their names and by what
;; they hold; also of a backend that is added later.
(define (%crypt-file-handle-backends #:optional name)
  (for-each
   (lambda (key)
     (define-file-handler key %crypt-file-visit %crypt-file-save #t))
   (append (crypt-suffixes) (crypt-types))))

(%crypt-file-handle-backends)
(add-hook! 'crypt-backend-hook %crypt-file-handle-backends)

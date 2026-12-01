;;; Hashes of files in the file manager: # computes the hash of the file on
;;; the line, or of the marked files, with an algorithm that is asked for.
;;; The work is done by sha256sum, b3sum and their like, which must be
;;; installed where the files are: a file of another host is hashed there
;;; and not fetched.

(define-option 'file-hash-programs
  '(("sha256" "sha256sum") ("blake3" "b3sum") ("sha512" "sha512sum")
    ("sha1" "sha1sum") ("md5" "md5sum"))
  "The ways to hash a file, in the order that they are offered: lists of a
name and the program that computes it. The program is given the name of
the file and writes the hash first on its line, as sha256sum does.")

;; Where a file is, for telling the user: the start of its name that names
;; the host, or this machine.
(define (%hash-place path)
  (if (file-remote? path)
      (string-append "at " (file-remote-prefix path))
      "on this machine"))

(define (file-hash path algorithm)
  "The hash of a file as a string of hexadecimal digits. The algorithm is
one of the names of the file-hash-programs option, such as \"sha256\". Its
program runs on the host of the file, while the editor goes on working."
  (let* ((entry (or (assoc algorithm (option 'file-hash-programs))
                    (error (string-append "There is no way to hash called " algorithm))))
         (program (cadr entry))
         ;; Through env, which is everywhere and says with its status
         ;; that the program is not: starting a program that is not
         ;; there is otherwise an error on this machine and a status on
         ;; another host.
         (result (run-process-in
                  (if (file-remote? path) (file-name-directory path) 'local)
                  "env" (list program "--" (file-local-name path))))
         (said (string-trim (caddr result))))
    (cond
     [(eqv? (car result) 0)
      (let ((word (car (string-split (string-trim (cadr result)) " "))))
        ;; A name that had to be written with escapes is marked so.
        (if (string-prefix? "\\" word)
            (substring word 1 (string-length word))
            word))]
     [(or (eqv? (car result) 127) (string-null? said))
      (error (string-append program " is not installed " (%hash-place path)))]
     [else (error said)])))

;; Whether a string is hexadecimal digits and nothing else.
(define (%hash-hexadecimal? text)
  (and (not (string-null? text))
       (every (lambda (char)
                (or (char-numeric? char)
                    (memv (char-downcase char) '(#\a #\b #\c #\d #\e #\f))))
              (string->list text))))

;; The hash that this put on the kill ring last, which is not one that the
;; user brought to compare a file with.
(define %hash-own #f)

;; What was copied last, if it may be a hash to compare `hash` with: one
;; of the same length that came from elsewhere. Else #f.
(define (%hash-copied hash)
  (let* ((kill (current-kill))
         (copied (and kill (string-trim kill))))
    (and copied
         (not (equal? kill %hash-own))
         (= (string-length copied) (string-length hash))
         (%hash-hexadecimal? copied)
         copied)))

;; The names of the algorithms, the one that was used last first.
(define (%hash-algorithms)
  (let* ((names (map car (option 'file-hash-programs)))
         (used (history-entries 'file-hash))
         (last (and (pair? used) (member (car used) names) (car used))))
    (if last
        (cons last (delete last names))
        names)))

;; Shows the hashes of several files, pairs of a file and its hash, in a
;; buffer of their own: lines as the programs write them, and read them
;; to check files, with the names as they are from `directory`.
(define (%hash-show pairs directory)
  (select-other-window)
  (switch-to-buffer "*Hashes*")
  (set-buffer-read-only! #f)
  (special-mode)
  (%replace-buffer-text!
   (apply string-append
          (map (lambda (pair)
                 (string-append
                  (cdr pair) "  "
                  (if (string-prefix? directory (car pair))
                      (substring (car pair) (string-length directory)
                                 (string-length (car pair)))
                      (abbreviate-file-name (car pair)))
                  "\n"))
               pairs)))
  (set-buffer-read-only! #t)
  (goto-char 0))

(define-command (dired-do-hash)
  "Compute the hash of the file on this line, or of the marked files, with
an algorithm that is asked for: those of the file-hash-programs option,
the one used last first. The hash of one file is shown and put on the
kill ring. If what was copied last is a hash of the same length, the
answer is whether the file matches it, and the kill ring is left as it
is: copy the hash that a file should have, and press this. The hashes of
several files are listed in a buffer."
  (let ((paths (dired-marked-files))
        (directory (let ((directory (dired-directory)))
                     (if (string-suffix? "/" directory)
                         directory
                         (string-append directory "/")))))
    (for-each (lambda (path)
                (when (file-directory? path)
                  (error (string-append (file-name-nondirectory path) " is a directory"))))
              paths)
    (let* ((what (if (null? (cdr paths))
                     (file-name-nondirectory (car paths))
                     (string-append (number->string (length paths)) " files")))
           (algorithm (completing-read (string-append "Hash " what " with: ")
                                       (%hash-algorithms) 'file-hash)))
      ;; A large file takes its time, and nothing is asked after it.
      (release-input!)
      (message "Hashing " what "...")
      (let ((pairs (map (lambda (path) (cons path (file-hash path algorithm))) paths)))
        (cond
         [(pair? (cdr pairs))
          (%hash-show pairs directory)
          (message algorithm " of " what)]
         [else
          (let* ((hash (cdar pairs))
                 (copied (%hash-copied hash)))
            (cond
             [(not copied)
              (kill-new hash)
              (set! %hash-own hash)
              (message algorithm " of " what ": " hash " (copied)")]
             [(equal? (string-downcase copied) (string-downcase hash))
              (message algorithm " of " what " matches what was copied")]
             [else
              (message algorithm " of " what " DIFFERS from what was copied: " hash)]))])))))

(define-key 'dired-mode "#" 'dired-do-hash)

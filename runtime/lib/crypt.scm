;;; Encrypting and decrypting, with gpg and with age behind one interface:
;;; what reads and writes encrypted files and the password store is built
;;; on this. The programs do the work. The plain text goes to them and
;;; comes from them through pipes, and is never in a file; the cipher text
;;; is written under another name first and then given the file's name.
;;;
;;; A backend is found by what a file holds, where its start says so, and
;;; else by the end of its name. `define-crypt-backend` adds one: a name
;;; and what it can do, each under a keyword.

(module crypt
  (export define-crypt-backend crypt-backends crypt-backend-ref
          crypt-backend crypt-suffixes crypt-types
          crypt-decrypt crypt-encrypt crypt-recipients crypt-encrypted?
          crypt-keys crypt-write-through))

(define-option 'crypt-gpg-program "gpg"
  "The program that encrypts and decrypts OpenPGP files, those whose names
end in .gpg or .asc.")

(define-option 'crypt-age-program #f
  "The program that encrypts and decrypts age files, those whose names end
in .age. #f takes rage if it is installed, since it can ask for a
passphrase through pinentry, and else age.")

(define-option 'crypt-age-identities '()
  "The files with the keys that age decrypts with. When empty, they are
those that exist of ~/.config/age/keys.txt, ~/.ssh/id_ed25519 and
~/.ssh/id_rsa.")

(define-option 'crypt-pinentry 'agent
  "Who asks for a passphrase or a PIN when gpg needs one: agent leaves it
to gpg's own agent and its pinentry program, and loopback asks in the
minibuffer, which also works in a terminal and over ssh. The editor does not
keep what is typed.")

(define-option 'crypt-environment '()
  "Environment variables for the programs that encrypt and decrypt, as a
list of lists of a name and a value: GNUPGHOME, for one.")

;;; Backends

;; Lists of a name and what the backend can do: the keywords of
;; define-crypt-backend and their values in turn, all of them.
(define %crypt-backends '())

(define (%crypt-property properties key)
  (let loop ((rest properties))
    (cond
     [(or (null? rest) (null? (cdr rest))) #f]
     [(eq? (car rest) key) rest]
     [else (loop (cddr rest))])))

(define (define-crypt-backend name
          #:key (suffixes '()) (types '()) decrypt encrypt
          (recipients (lambda (file) #f))
          (keys (lambda () '()))
          (encrypted? (lambda (file) #t))
          recipients-file read-recipients ask)
  "Adds a way to encrypt and decrypt. After the name come keywords, each
with its value, and only #:decrypt and #:encrypt have to be there:

#:suffixes, the ends of the names of its files, as (\".age\").
#:types, the media types of its files, which is what `file-type` says of
a file from its start: a file that holds such data is the backend's
whatever its name.
#:decrypt, a procedure that gets a file's name and returns its plain text.
#:encrypt, one that gets a text, the recipients and a file's name, and
writes the file. The recipients are a list, or the symbol passphrase for a
file that a passphrase opens; a backend that cannot do that says so with
an error.
#:recipients, one that gets a file's name and returns who it is encrypted
to, as #:encrypt takes them, or #f if the file does not say.
#:keys, one that returns what there is to encrypt to, as lists of a
recipient and a description.
#:encrypted?, one that gets a file's name and says whether what the file
holds is encrypted. Without it, every file of the backend is taken to be.
#:recipients-file, the name of the file that lists who the files of a
directory and of those under it are for, as \".gpg-id\".
#:read-recipients, one that gets the name of such a file and returns the
recipients. Without it, they are the lines of the file.
#:ask, one that gets the name of a new file and asks the user who it is
for. Without it, a line is read.

A backend that is defined again is replaced. `crypt-backend-hook` runs
with the name."
  (unless (and decrypt encrypt)
    (error "define-crypt-backend: a backend needs #:decrypt and #:encrypt" name))
  (set! %crypt-backends
        (cons (list name
                    (list #:suffixes suffixes #:types types
                          #:decrypt decrypt #:encrypt encrypt
                          #:recipients recipients #:keys keys
                          #:encrypted? encrypted?
                          #:recipients-file recipients-file
                          #:read-recipients read-recipients #:ask ask))
              (filter (lambda (backend) (not (eq? (car backend) name)))
                      %crypt-backends)))
  (run-hooks 'crypt-backend-hook name))

(define (crypt-backends)
  "The names of the backends there are: gpg, age and those that were
added."
  (map car %crypt-backends))

(define (crypt-backend-ref backend key)
  "What a backend was defined with for a keyword of `define-crypt-backend`,
or what stands for it if the backend did not say: (crypt-backend-ref 'age
#:suffixes). An error for a backend or a keyword that there is not."
  (let ((entry (or (assq backend %crypt-backends)
                   (error "There is no such backend" backend))))
    (cadr (or (%crypt-property (cadr entry) key)
              (error "Not a keyword of a backend" key)))))

;; The media type of a file that is here, or #f.
(define (%crypt-type file)
  (guard (e (#t #f))
    (and (not (file-remote? file))
         (file-exists? file)
         (not (file-directory? file))
         (file-type file))))

(define (crypt-backend file)
  "The name of the backend for a file: gpg or age, or one that was added.
What a file that is there holds decides, where its start says so, and else
the end of its name. #f for a file that is not an encrypted one."
  (let* ((type (%crypt-type file))
         (names (crypt-backends)))
    (or (and type
             (find (lambda (name) (member type (crypt-backend-ref name #:types)))
                   names))
        (find (lambda (name)
                (any (lambda (suffix) (string-suffix? suffix file))
                     (crypt-backend-ref name #:suffixes)))
              names))))

(define (crypt-suffixes)
  "The ends of the names of the files that can be decrypted."
  (append-map (lambda (name) (crypt-backend-ref name #:suffixes)) (crypt-backends)))

(define (crypt-types)
  "The media types of the files that can be decrypted whatever their
names: what `file-type` says of them."
  (append-map (lambda (name) (crypt-backend-ref name #:types)) (crypt-backends)))

;; The backend of a file, or an error.
(define (%crypt-of file)
  (or (crypt-backend file)
      (error (string-append (file-name-nondirectory file)
                            " is not an encrypted file by its name"))))

(define (%crypt-here! file)
  (when (file-remote? file)
    (error "Files on another host are not encrypted or decrypted: copy them here first")))

(define (crypt-decrypt file)
  "The plain text of an encrypted file. The key's owner is asked for a
passphrase or a PIN if one is needed. It is an error if the file cannot be
decrypted, with the reason."
  (%crypt-here! file)
  (keep-from-program! "what is encrypted")
  ((crypt-backend-ref (%crypt-of file) #:decrypt) (expand-file-name file)))

(define (crypt-encrypt text recipients file)
  "Writes a text to a file, encrypted to a list of recipients: for gpg,
what names a key, such as a fingerprint or an address; for age, a public
key, or the name of a file of them. With the symbol passphrase for the
recipients, the file is one that a passphrase opens, which the user is
asked for. The file is replaced only when all of it is written, and keeps
the permissions that it had."
  (%crypt-here! file)
  (when (null? recipients)
    (error (string-append "There is nobody to encrypt "
                          (file-name-nondirectory file) " to")))
  ((crypt-backend-ref (%crypt-of file) #:encrypt)
   text recipients (expand-file-name file)))

(define (crypt-recipients file)
  "Who an encrypted file is encrypted to, as crypt-encrypt takes them: a
list, or the symbol passphrase for a file that a passphrase opens. #f if
the file does not say, as an age file with keys does not."
  (%crypt-here! file)
  ((crypt-backend-ref (%crypt-of file) #:recipients) (expand-file-name file)))

(define (crypt-encrypted? file)
  "Whether what a file holds is encrypted, for a file that is an encrypted
one by its name: #f for plain text under such a name, as a program leaves
that decrypts a file for an editor and keeps the name. Only what the file
starts with is looked at. A file that is empty or cannot be read counts as
encrypted, and so does one whose backend cannot tell."
  (%crypt-here! file)
  (and ((crypt-backend-ref (%crypt-of file) #:encrypted?) (expand-file-name file))
       #t))

(define (crypt-keys backend)
  "What can be encrypted to with a backend, gpg or age: lists of a
recipient and a description of it. Empty for a backend that keeps no
keys."
  (if (memq backend (crypt-backends))
      ((crypt-backend-ref backend #:keys))
      '()))

;;; Running the programs

(define (%crypt-run program arguments input)
  ;; On this machine, where the keys are, also for a file on another host:
  ;; what is decrypted is not given to the host.
  (run-process-in 'local program arguments input (option 'crypt-environment)))

(define (crypt-write-through file write)
  "Writes a file through a procedure that is given another name in the
same directory, and gives that the file's name if the procedure returns:
the file is whole or as it was, and keeps the permissions that it had."
  (let ((temporary (string-append
                    file ".tmp"
                    (apply string-append (map number->string (random-bytes 6))))))
    (guard (e (#t (when (file-exists? temporary) (delete-file temporary))
                  (raise e)))
      (write temporary)
      (replace-file temporary file))))

;; Whether a file is encrypted, by what its text starts with: `plain?`
;; gets the text of a file that is not empty and says whether it is plain.
;; A file that is empty or cannot be read is left to the program, which
;; says what is wrong with it.
(define (%crypt-encrypted-by-start? file plain?)
  (guard (e (#t #t))
    (let ((text (read-file file)))
      (or (string-null? text) (not (plain? text))))))

;; Whether a file that is there starts with a text.
(define (%crypt-starts-with? file start)
  (guard (e (#t #f))
    (and (file-exists? file) (string-prefix? start (read-file file)))))

;; A new passphrase, typed twice.
(define (%crypt-new-passphrase name)
  (let ((first (read-passwd (string-append "Passphrase for " name ": ")))
        (again (read-passwd (string-append "Passphrase for " name " again: "))))
    (unless (string=? first again)
      (error (string-append name ": the passphrases are not the same")))
    (when (string-null? first)
      (error (string-append name ": a passphrase cannot be empty")))
    first))

(define (%crypt-lines text)
  (filter (lambda (line) (not (string-null? line)))
          (string-split text #\newline)))

;;; gpg

(define (%gpg-arguments . more)
  (append '("--batch" "--quiet" "--yes" "--status-fd" "2") more))

;; What went wrong, in words, from what gpg wrote: its status lines say
;; it for a program, and the other lines for a person.
(define (%gpg-complaint what result)
  (let* ((said (caddr result))
         (plain (filter (lambda (line) (not (string-prefix? "[GNUPG:]" line)))
                        (%crypt-lines said))))
    (define (says? text) (string-search said text))
    (string-append
     what ": "
     (cond
      [(and (not (car result)) (null? plain))
       (string-append (option 'crypt-gpg-program) " could not be run")]
      ;; No status: the program did not run, and the line says why.
      [(not (car result)) (car plain)]
      [(or (says? "BAD_PASSPHRASE") (says? "Bad passphrase")) "the passphrase is wrong"]
      [(says? "NO_SECKEY") "no key here can decrypt it"]
      [(or (says? "INV_RECP") (says? "Unusable public key") (says? "No public key"))
       "a recipient has no key here that can be used; a key must be there and trusted"]
      [(or (says? "CANCELED") (says? "cancelled") (says? "canceled"))
       "it was cancelled"]
      [(says? "No pinentry") "a passphrase is needed"]
      [(pair? plain) (car plain)]
      [else "gpg failed without saying why"]))))

(define (%gpg-decrypt file)
  (let* ((program (option 'crypt-gpg-program))
         (loopback? (eq? (option 'crypt-pinentry) 'loopback))
         (name (file-name-nondirectory file))
         ;; With loopback, the first try is one that asks nobody: it does
         ;; if the agent has the key open or the key needs nothing.
         (first (%crypt-run program
                            (apply %gpg-arguments
                                   (append (if loopback? '("--pinentry-mode" "error") '())
                                           (list "--decrypt" "--" file)))
                            "")))
    (cond
     [(eqv? (car first) 0) (cadr first)]
     [(and loopback? (string-search (caddr first) "No pinentry"))
      (let* ((passphrase (read-passwd (string-append "Passphrase for " name ": ")))
             (second (%crypt-run program
                                 (%gpg-arguments "--pinentry-mode" "loopback"
                                                 "--passphrase-fd" "0"
                                                 "--decrypt" "--" file)
                                 (string-append passphrase "\n"))))
        (if (eqv? (car second) 0)
            (cadr second)
            (error (%gpg-complaint name second))))]
     [else (error (%gpg-complaint name first))])))

;; For a passphrase with loopback, gpg reads the passphrase as the first
;; line of what it is given, and the text after it.
(define (%gpg-encrypt text recipients file)
  (let* ((passphrase? (eq? recipients 'passphrase))
         (loopback? (and passphrase? (eq? (option 'crypt-pinentry) 'loopback)))
         (name (file-name-nondirectory file))
         (passphrase (and loopback? (%crypt-new-passphrase name)))
         ;; A file that was written as text stays so.
         (armor? (or (string-suffix? ".asc" file)
                     (%crypt-starts-with? file "-----BEGIN PGP"))))
    (crypt-write-through
     file
     (lambda (temporary)
       (let ((result (%crypt-run
                      (option 'crypt-gpg-program)
                      (apply %gpg-arguments
                             (append
                              ;; As pass does: what is short is not made
                              ;; shorter, and nobody is added.
                              '("--compress-algo=none" "--no-encrypt-to")
                              (if armor? '("--armor") '())
                              (if loopback?
                                  '("--pinentry-mode" "loopback" "--passphrase-fd" "0")
                                  '())
                              (if passphrase?
                                  '()
                                  (append-map (lambda (recipient)
                                                (list "--recipient" recipient))
                                              recipients))
                              (list "--output" temporary
                                    (if passphrase? "--symmetric" "--encrypt"))))
                      (if loopback? (string-append passphrase "\n" text) text))))
         (unless (eqv? (car result) 0)
           (error (%gpg-complaint name result))))))))

;; The keys that a file is encrypted to, by their ids, from the status
;; lines of a run that decrypts nothing.
(define (%gpg-recipients file)
  (let* ((result (%crypt-run (option 'crypt-gpg-program)
                             (%gpg-arguments "--list-only" "--decrypt" "--" file)
                             ""))
         (ids (filter-map
               (lambda (line)
                 (and (string-prefix? "[GNUPG:] ENC_TO " line)
                      (let ((words (string-split line #\space)))
                        (and (> (length words) 2) (list-ref words 2)))))
               (%crypt-lines (caddr result)))))
    ;; An id of all zeros is a recipient that the file does not name.
    (let ((named (filter (lambda (id) (not (string=? id "0000000000000000"))) ids)))
      (cond
       [(pair? named) (delete-duplicates named)]
       [(pair? ids) #f]
       [(%gpg-passphrase-file? file) 'passphrase]
       [else #f]))))

;; Whether a file is one that a passphrase opens, from the packets that it
;; is made of: nobody is asked for anything.
(define (%gpg-passphrase-file? file)
  (let ((result (%crypt-run (option 'crypt-gpg-program)
                            (list "--batch" "--pinentry-mode" "error"
                                  "--list-packets" "--" file)
                            "")))
    (and (string-search (cadr result) ":symkey enc packet:") #t)))

;; Asks who a new file is for, with the keys there are.
(define (%gpg-ask file)
  (let* ((keys (crypt-keys 'gpg))
         (passphrase "a passphrase")
         (chosen (completing-read
                  (string-append "Encrypt " (file-name-nondirectory file) " to: ")
                  (append (map (lambda (key) (list (cadr key) (car key))) keys)
                          (list (list passphrase "no key")))
                  'crypt-key))
         (key (find (lambda (key) (equal? (cadr key) chosen)) keys)))
    (cond
     [key (list (car key))]
     [(equal? chosen passphrase) 'passphrase]
     [else (list chosen)])))

;; The public keys, as lists of a fingerprint and the first name on the
;; key, from the listing that gpg makes for programs.
(define (%gpg-keys)
  (let ((result (%crypt-run (option 'crypt-gpg-program)
                            '("--batch" "--list-keys" "--with-colons")
                            "")))
    (unless (eqv? (car result) 0)
      (error (%gpg-complaint "The keys" result)))
    (let loop ((lines (%crypt-lines (cadr result)))
               (fingerprint #f)
               (wanted? #f)
               (keys '()))
      (if (null? lines)
          (reverse keys)
          (let* ((fields (string-split (car lines) #\:))
                 (kind (car fields)))
            (cond
             ;; A key starts; the fingerprint that follows is its own, and
             ;; those after it are of its parts.
             [(equal? kind "pub") (loop (cdr lines) #f #t keys)]
             [(and (equal? kind "fpr") wanted? (not fingerprint) (> (length fields) 9))
              (loop (cdr lines) (list-ref fields 9) #t keys)]
             [(and (equal? kind "uid") wanted? fingerprint (> (length fields) 9))
              (loop (cdr lines) #f #f
                    (cons (list fingerprint (list-ref fields 9)) keys))]
             [else (loop (cdr lines) fingerprint wanted? keys)]))))))

;; An OpenPGP file starts with a byte above those of ASCII, or with the
;; line that says that it is one written in ASCII.
(define (%gpg-encrypted? file)
  (%crypt-encrypted-by-start?
   file
   (lambda (text)
     (and (< (char->integer (string-ref text 0)) 128)
          (not (string-prefix? "-----BEGIN PGP" text))))))

(define-crypt-backend 'gpg
  #:suffixes '(".gpg" ".asc")
  #:types '("application/pgp-encrypted")
  #:decrypt %gpg-decrypt
  #:encrypt %gpg-encrypt
  #:recipients %gpg-recipients
  #:keys %gpg-keys
  #:encrypted? %gpg-encrypted?
  #:recipients-file ".gpg-id"
  #:ask %gpg-ask)

;;; age

;; Whether rage is there, found out once.
(define %crypt-rage 'unknown)

(define (%age-program)
  (or (option 'crypt-age-program)
      (begin
        (when (eq? %crypt-rage 'unknown)
          (set! %crypt-rage
                (eqv? (car (%crypt-run "rage" '("--version") "")) 0)))
        (if %crypt-rage "rage" "age"))))

(define (%age-identities)
  (let ((given (option 'crypt-age-identities)))
    (map expand-file-name
         (if (pair? given)
             given
             (filter (lambda (file) (file-exists? (expand-file-name file)))
                     '("~/.config/age/keys.txt" "~/.ssh/id_ed25519" "~/.ssh/id_rsa"))))))

(define (%age-complaint what result)
  (let ((lines (%crypt-lines (caddr result))))
    (string-append
     what ": "
     (cond
      [(and (not (car result)) (null? lines)) "the age program could not be run"]
      [(pair? lines) (car lines)]
      [else "age failed without saying why"]))))

;; An age file says in its first lines what opens it: a line for each
;; key, or one for a passphrase. A file that was written as text does not.
(define (%age-recipients file)
  (guard (e (#t #f))
    (let loop ((lines (string-split (read-file file) #\newline)))
      (cond
       [(or (null? lines) (string-prefix? "---" (car lines))) #f]
       [(string-prefix? "-> scrypt " (car lines)) 'passphrase]
       [else (loop (cdr lines))]))))

;; Whether the program is rage, which asks for a passphrase with pinentry
;; where age wants a terminal.
(define (%age-rage?)
  (equal? (file-name-nondirectory (%age-program)) "rage"))

(define (%age-decrypt file)
  (let* ((passphrase? (eq? (%age-recipients file) 'passphrase))
         (identities (if passphrase? '() (%age-identities))))
    (when (and (not passphrase?) (null? identities))
      (error "There is no key to decrypt with: see the crypt-age-identities option"))
    (let ((result (%crypt-run (%age-program)
                              (append '("--decrypt")
                                      (append-map (lambda (identity)
                                                    (list "--identity" identity))
                                                  identities)
                                      (list "--" file))
                              "")))
      (if (eqv? (car result) 0)
          (cadr result)
          (error (%age-complaint (file-name-nondirectory file) result))))))

;; A recipient is a public key as text, or the name of a file of them.
(define (%age-recipient-arguments recipient)
  (if (or (string-prefix? "age1" recipient) (string-prefix? "ssh-" recipient))
      (list "--recipient" recipient)
      (list "--recipients-file" (expand-file-name recipient))))

(define (%age-encrypt text recipients file)
  (let ((passphrase? (eq? recipients 'passphrase))
        ;; A file that was written as text stays so.
        (armor? (%crypt-starts-with? file "-----BEGIN AGE ENCRYPTED FILE-----")))
    (when (and passphrase? (not (%age-rage?)))
      (error (string-append
              (file-name-nondirectory file)
              ": age asks for a passphrase at a terminal only; rage asks as gpg does")))
    (crypt-write-through
     file
     (lambda (temporary)
       (let ((result (%crypt-run (%age-program)
                                 (append '("--encrypt")
                                         (if armor? '("--armor") '())
                                         (if passphrase?
                                             '("--passphrase")
                                             (append-map %age-recipient-arguments
                                                         recipients))
                                         (list "--output" temporary))
                                 text)))
         (unless (eqv? (car result) 0)
           (error (%age-complaint (file-name-nondirectory file) result))))))))

;; Asks who a new file is for: there is no list of keys to choose from.
(define (%age-ask file)
  (let ((answer (string-trim
                 (read-string
                  (string-append "Encrypt " (file-name-nondirectory file)
                                 " to (a public key or a file of them; nothing for a passphrase): ")))))
    (if (string-null? answer) 'passphrase (list answer))))

;; Every age file starts with one of two lines.
(define (%age-encrypted? file)
  (%crypt-encrypted-by-start?
   file
   (lambda (text)
     (not (or (string-prefix? "age-encryption.org/v1" text)
              (string-prefix? "-----BEGIN AGE ENCRYPTED FILE-----" text))))))

(define-crypt-backend 'age
  #:suffixes '(".age")
  #:types '("application/age")
  #:decrypt %age-decrypt
  #:encrypt %age-encrypt
  #:recipients %age-recipients
  #:encrypted? %age-encrypted?
  #:recipients-file ".age-recipients"
  ;; age reads a file of recipients itself.
  #:read-recipients list
  #:ask %age-ask)

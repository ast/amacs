;;; Mail: mailboxes and their messages in buffers.
;;;
;;; The editor does not speak IMAP itself. A program beside it does,
;;; `amacs-mail`, which also reads the messages as they are sent and keeps
;;; those that it fetched. The two talk in lines of JSON on the program's
;;; standard input and output, as with Matrix:
;;;
;;;   {"id": 1, "method": "messages", "params": {...}}   a request
;;;   {"id": 1, "result": ...}                           its answer, or
;;;   {"id": 1, "error": "what went wrong"}
;;;   {"event": "mailboxes", ...}                        what happened meanwhile
;;;
;;; The program knows of no server: the accounts are the mail-accounts
;;; option, and each time it starts it is told them. M-x mail lists the
;;; mailboxes of each account; RET on a mailbox lists its messages, and
;;; RET on a message shows it, which marks it as read. The keys of a list
;;; are those of mu4e in Emacs, but that they act at once: ! and u mark
;;; messages as read and not read, + and - put a star on and take it off,
;;; r, d and S move them to the archive, the trash and the spam, and m to
;;; a mailbox that is asked for: the message of the line, or those of the
;;; region. The program waits for new mail and tells of it. A list shows
;;; the answers to a message under it, yours from the mailbox of sent
;;; mail among them, and s lists the messages of a mailbox that have some
;;; words, / those of all accounts. A message that is HTML only is laid out
;;; as the entries of feeds are; o opens a file that came with a message
;;; and e saves it.
;;;
;;; C writes a message, R answers one, W answers all that it went to, F
;;; sends it on and E goes on with a draft, each in a buffer that has the
;;; header above a line and the text under it; C-c C-c sends it.
;;;
;;; The words that the user sees are in Simplified Technical English.

(module mail
  (export %mail-password %mail-event %mail-mailboxes %mail-lists))

(define-option 'mail-accounts '()
  "Your mail accounts: a list, and each account a list of lists of a name
and its value. For example, for a bridge on this computer:
  (set-option! 'mail-accounts
    '(((address \"me@example.org\")
       (name \"My Name\")
       (imap \"127.0.0.1\" 1143 starttls)
       (secret \"protonmail-bridge\")
       (certificate \"47:CF:...\"))))
address is the address of the account, and the name that it has here.
name is your name, for the mail that you write. imap is the host, the port
and how the connection is kept from others: starttls, tls (from the first
byte, as on port 993) or none. smtp is the same for the server that takes
mail to send, as (smtp \"127.0.0.1\" 1025 starttls): an account without
it can only read. save-sent says whether a message that was sent is put
into the mailbox for what was sent, which it is unless this is #f: for a
server that does that itself, give (save-sent #f). signature is text
that a message that you write ends with, after a line of two dashes. user is the
name to log in with, and the address if it is not there. secret is the host
that the password is kept under: secret-get is asked for it with the
address as the user, so with the password store the entry is
secret/address. Without a password there, M-x mail asks for one.
certificate is the SHA-256 of the certificate of the server, for a server
that made its own: M-x mail says what it is when the server is not
trusted.")

(define-option 'mail-program '("amacs-mail")
  "The program that speaks to mail servers for the editor, and its
arguments.")

(define-option 'mail-mark-read #t
  "Whether a message that is shown is marked as read on the server.")

(define-option 'mail-notify #t
  "Whether mail that comes is shown by the desktop too, and not only in the
echo area.")

(define-option 'mail-notify-program '("notify-send" "--app-name=amacs")
  "The program that shows new mail on the desktop, and its first arguments.
Who the mail is from and what it is about are given after them.")

(define-option 'mail-people-file 'state
  "Where the people are kept that the listed messages are from and to, for
TAB to choose an address from when a message is written: the name of a
file, or the symbol state for the file amacs/mail-people in the directory
that XDG_STATE_HOME names (~/.local/state without it), or #f to keep them
only for as long as the editor runs.")

(define-option 'mail-mode-line #t
  "Whether the mode line of the selected window says how many messages of
your inboxes are not read, as Mail 3, in every buffer.")

(define-option 'mail-page 50
  "How many messages of a mailbox are listed at first, and how many more >
adds.")

(define-option 'mail-threads #t
  "Whether a list of messages shows the answers to a message under it, the
newest talk first. If not, the messages are in the order in which they
came, the newest first. P in a list changes it.")

(define-option 'mail-threads-sent #t
  "Whether your answers are shown in the threads of a mailbox: the messages
of the mailbox for sent mail that are of a talk of the listed messages.
Without them a thread has only what others wrote, where the server keeps
what you sent in a mailbox of its own.")

(define-option 'mail-prefer-html #f
  "Whether a message that has its text both plain and as HTML is shown as
HTML at first. h in a message changes between the two.")

(define-option 'mail-inline-images #t
  "Whether the pictures that came with a message are shown in it, in a
frame that draws pictures: where the HTML of the message has them, or
under their names. They are as high as the inline-images-max-rows option
lets them be at most. A picture that a message only names on the net is
never fetched, so who sent the message does not learn that it was read.")

(define-option 'mail-save-directory "~/Downloads"
  "The directory that e in a message suggests for a file to save.")

(set-face! 'mail-heading 'fg 'blue 'bold #t)
(set-face! 'mail-unread 'bold #t)
(set-face! 'mail-note 'fg 'fg-dim 'italic #t)
(set-face! 'mail-date 'fg 'fg-dim)
(set-face! 'mail-sender 'fg 'cyan)
(set-face! 'mail-flag 'fg 'yellow 'bold #t)
(set-face! 'mail-header 'fg 'cyan 'bold #t)

;;; State

(define %mail-process #f)
(define %mail-input "")
(define %mail-next-id 0)
(define %mail-pending (make-hash-table))
;; What the program last said of each account, by its address: a pair of
;; "connecting", "ready" or "error" and a sentence or #f.
(define %mail-states (make-hash-table))
;; The mailboxes of each account, by its address, as the program told
;; them.
(define %mail-mailboxes (make-hash-table))
;; What each row of the list of mailboxes is, from the first row: a pair
;; of an address and a mailbox, or #f.
(define %mail-rows '())
;; The list of messages that each buffer shows, by the buffer's name.
(define %mail-lists (make-hash-table))
;; What names the message of each line of each list, as its buffer has
;; them, by the name of the buffer.
(define %mail-drawn-uids (make-hash-table))
;; The people that the messages which were listed are from and to, as a
;; header has them, by their addresses in small letters: who an address
;; can be chosen from when a message is written.
(define %mail-people-known (make-hash-table))
;; Whether the file of them was read, whether one of them is new since it
;; was written, and whether it is about to be written.
(define %mail-people-read #f)
(define %mail-people-changed #f)
(define %mail-people-save-due #f)
;; Why the program is not running, if it stopped by itself.
(define %mail-note #f)
(define %mail-redraw-due #f)

(define %mail-buffer "*mail*")
(define %mail-message-buffer "*mail message*")
;; The buffer of the list that the shown message is of, and what names
;; the message among those of all mailboxes (%mail-key).
(define %mail-shown #f)
;; The shown message, as the program gave it.
(define %mail-shown-message #f)
;; Whether the shown message is shown as HTML.
(define %mail-shown-html #f)
;; The links of the shown message: lists of where each starts, where it
;; ends and its target.
(define %mail-shown-links '())
;; How many times a message was drawn: what is fetched for one drawing is
;; not put into the next.
(define %mail-drawn 0)

;; A place that a list has messages from: a mailbox of an account, how
;; many messages it has or how many were found in it, and whether there
;; are earlier ones. `related` is #t for a mailbox whose messages are only
;; shown where they are of a talk of the others: the one for sent mail.
(define-record-type <mail-source>
  (%make-mail-source account mailbox related more total loading)
  mail-source?
  (account mail-source-account)
  (mailbox mail-source-mailbox)
  (related mail-source-related?)
  (more mail-source-more? %mail-source-set-more!)
  (total mail-source-total %mail-source-set-total!)
  (loading mail-source-loading? %mail-source-set-loading!))

;; A list of messages: the mailbox that it is of, the messages, the newest
;; first, and the places that they are from, which is that mailbox and
;; can be more. A list of what a search found has the words that were
;; searched for. Each message says where it is from, with the keys
;; `account` and `mailbox` (the id), so that a list can hold those of
;; several mailboxes.
(define-record-type <mail-list>
  (%make-mail-list account mailbox query messages sources)
  mail-list?
  (account mail-list-account)
  (mailbox mail-list-mailbox)
  (query mail-list-query)
  (messages mail-list-messages %mail-list-set-messages!)
  (sources mail-list-sources))

(define (%mail-main-sources view)
  (filter (lambda (source) (not (mail-source-related? source))) (mail-list-sources view)))

(define (%mail-list-total view)
  ;; How many messages the mailboxes of a list have, or how many were
  ;; found.
  (apply + (map mail-source-total (%mail-main-sources view))))

(define (%mail-list-more? view)
  ;; Whether a mailbox of a list has earlier messages than the listed.
  (and (find mail-source-more? (%mail-main-sources view)) #t))

(define (%mail-list-loading? view)
  (and (find mail-source-loading? (mail-list-sources view)) #t))

(define (%mail-tagged message address id related)
  ;; A message with where it is from.
  (append (list (cons 'account address) (cons 'mailbox id))
          (if related (list (cons 'related #t)) '())
          message))

(define (%mail-key message)
  ;; What names a message among those of all mailboxes: a uid is a name
  ;; in one mailbox only.
  (let ((address (json-ref message 'account #f)))
    (if address
        (string-append address "\x0;" (json-ref message 'mailbox "") "\x0;"
                       (number->string (json-ref message 'uid)))
        (json-ref message 'uid))))

(define (%mail-main-messages view)
  ;; The messages of a list without those that are only there for the
  ;; threads.
  (filter (lambda (message) (not (json-ref message 'related #f)))
          (mail-list-messages view)))

(define (%mail-get object key)
  ;; The value of a key, with #f for one that is not there or is null.
  (let ((value (json-ref object key)))
    (if (eq? value 'null) #f value)))

(define (%mail-list value)
  (if (vector? value) (vector->list value) '()))

;;; The accounts

(define (%mail-account-values account key)
  ;; What follows a name in an account of the option, as a list.
  (let ((entry (and (list? account)
                    (assq key (filter pair? account)))))
    (if (and entry (list? entry)) (cdr entry) '())))

(define (%mail-account-ref account key)
  ;; The one value of a name of an account of the option, or #f.
  (let ((values (%mail-account-values account key)))
    (and (pair? values) (car values))))

(define (%mail-address account)
  (let ((address (%mail-account-ref account 'address)))
    (unless (string? address)
      (error "An account of mail-accounts has no address."))
    address))

(define (%mail-password account)
  ;; The password of an account: the secret that it names, or one typed.
  (let ((address (%mail-address account))
        (host (%mail-account-ref account 'secret)))
    (or (and (string? host)
             (guard (e (#t #f)) (secret-get #:host host #:user address)))
        (read-passwd (string-append "Password of " address ": ")))))

(define (%mail-server-params address name values)
  ;; A server of an account as the program is told it: the host, the port
  ;; and the security that follow its name in the option.
  (unless (and (>= (length values) 2) (string? (car values)) (integer? (cadr values)))
    (error (string-append "The account " address " needs (" name
                          " host port) in mail-accounts.")))
  (json-object 'host (car values)
               'port (cadr values)
               'security (symbol->string (if (pair? (cddr values)) (caddr values) 'starttls))))

(define (%mail-account-params account)
  ;; An account as the program is told it.
  (let* ((address (%mail-address account))
         (imap (%mail-account-values account 'imap))
         (smtp (%mail-account-values account 'smtp))
         (save-sent (%mail-account-values account 'save-sent))
         (certificate (%mail-account-ref account 'certificate)))
    (unless (and (>= (length imap) 2)
                 (string? (car imap)) (integer? (cadr imap)))
      (error (string-append "The account " address
                            " needs (imap host port) in mail-accounts.")))
    (json-object 'address address
                 'host (car imap)
                 'port (cadr imap)
                 'security (symbol->string (if (pair? (cddr imap)) (caddr imap) 'starttls))
                 'user (or (%mail-account-ref account 'user) address)
                 'password (%mail-password account)
                 'certificate (if (string? certificate) certificate 'null)
                 'smtp (if (pair? smtp) (%mail-server-params address "smtp" smtp) 'null)
                 'save_sent (not (and (pair? save-sent) (eq? (car save-sent) #f))))))

;;; The connection

(define (%mail-request method params callback)
  ;; Sends a request. The callback, if there is one, is called with the
  ;; result and the error, of which one is #f.
  (unless %mail-process (error "Mail is not running. Use M-x mail."))
  (let ((id %mail-next-id))
    (set! %mail-next-id (+ id 1))
    (when callback (hash-table-set! %mail-pending id callback))
    (process-send-string
     %mail-process
     (string-append (json-encode (json-object 'id id 'method method 'params params)) "\n"))
    id))

(define (%mail-report problem)
  ;; Says what went wrong with a request, if something did.
  (when (and problem (not (eq? problem 'null)))
    (message (string-append "Mail: " (if (string? problem) problem "the request failed")))))

(define (%mail-reporting result problem)
  (%mail-report problem))

(define (%mail-filter process text)
  ;; Whole lines of JSON are handled; a part line waits for its rest.
  (set! %mail-input (string-append %mail-input text))
  (let loop ()
    (let ((nl (string-search %mail-input "\n")))
      (when nl
        (let ((line (substring %mail-input 0 nl)))
          (set! %mail-input
                (substring %mail-input (+ nl 1) (string-length %mail-input)))
          (unless (equal? (string-trim line) "")
            (guard (e (#t (log-message
                           (string-append "mail: bad message: "
                                          (if (error-object? e) (error-object-message e) "?")))))
              (%mail-dispatch (json-decode line))))
          (loop))))))

(define (%mail-dispatch data)
  (let ((event (json-ref data 'event))
        (id (json-ref data 'id)))
    (cond [event (%mail-event event data)]
          [id (let ((callback (hash-table-ref %mail-pending id #f)))
                (when callback
                  (hash-table-delete! %mail-pending id)
                  (callback (json-ref data 'result) (%mail-get data 'error))))])))

(define (%mail-stderr process text)
  (log-message (string-append "mail: " (string-trim text))))

(define (%mail-sentinel process status)
  (when (equal? process %mail-process)
    (set! %mail-process #f)
    (set! %mail-states (make-hash-table))
    ;; What waits for an answer gets none: each is told so, and a list
    ;; that was being fetched is one that can be asked for again.
    (let ((pending %mail-pending))
      (set! %mail-pending (make-hash-table))
      (for-each (lambda (callback)
                  (guard (e (#t #f)) (callback #f "The mail program stopped.")))
                (hash-table-values pending)))
    (set! %mail-note
          (string-append "The mail program stopped"
                         (if status (string-append " (" (number->string status) ")") "")
                         ". Use M-x mail to start it again."))
    (%mail-changed!)))

(define (%mail-event event data)
  (cond
   [(equal? event "account")
    (hash-table-set! %mail-states (json-ref data 'account)
                     (cons (json-ref data 'state) (%mail-get data 'message)))
    (%mail-changed!)]
   [(equal? event "mailboxes")
    (hash-table-set! %mail-mailboxes (json-ref data 'account)
                     (%mail-list (json-ref data 'mailboxes)))
    (%mail-changed!)]
   [(equal? event "new-mail") (%mail-new-mail data)]
   [else #f]))

(define (%mail-new-mail data)
  ;; Mail came: say so, and bring the lists of its mailbox up to date.
  (let* ((messages (%mail-list (json-ref data 'messages)))
         (account (json-ref data 'account))
         (mailbox (json-ref data 'mailbox))
         (count (length messages)))
    (%mail-note-people! messages)
    (when (pair? messages)
      (let* ((newest (car messages))
             (who (%mail-people (json-ref newest 'from)))
             (what (if (= count 1)
                       (json-ref newest 'subject "")
                       (string-append (number->string count) " new messages"))))
        (message (string-append "Mail from " who ": " (%mail-one-line what)))
        (when (option 'mail-notify)
          (let ((program (option 'mail-notify-program)))
            ;; A desktop without the program is no reason to stop.
            (guard (e (#t #f))
              (start-process (car program)
                             (append (cdr program)
                                     ;; Not as an option of the program,
                                     ;; whatever the message is about.
                                     (list (string-append "Mail from " who)
                                           (if (string-prefix? "-" what)
                                               (string-append " " what)
                                               what))))))))
      (for-each
       (lambda (name)
         (let* ((view (hash-table-ref %mail-lists name #f))
                (source (and view
                             (not (mail-list-query view))
                             (find (lambda (source)
                                     (and (equal? (mail-source-account source) account)
                                          (equal? (json-ref (mail-source-mailbox source) 'id)
                                                  mailbox)))
                                   (%mail-main-sources view)))))
           (when source
             ;; The new ones before those that are there, each once.
             (let ((known (map %mail-key (mail-list-messages view)))
                   (new (map (lambda (message) (%mail-tagged message account mailbox #f))
                             messages)))
               (%mail-list-set-messages!
                view
                (%mail-merged view
                              (append (filter (lambda (message)
                                                (not (member (%mail-key message) known)))
                                              new)
                                      (mail-list-messages view))))
               (%mail-source-set-total! source (+ (mail-source-total source) count))))))
       (hash-table-keys %mail-lists))
      (%mail-changed!))))

(define (%mail-start!)
  (let ((accounts (option 'mail-accounts)))
    (unless (pair? accounts)
      (error "Set the mail-accounts option to your mail accounts first."))
    (%mail-load-people!)
    ;; The passwords are asked for before the program is started.
    (let ((params (map %mail-account-params accounts)))
      (set! %mail-input "")
      (set! %mail-next-id 0)
      (set! %mail-pending (make-hash-table))
      (set! %mail-states (make-hash-table))
      (set! %mail-mailboxes (make-hash-table))
      (set! %mail-note #f)
      (set! %mail-process
            ;; A checkout does not build the program unless it is asked to.
            (guard (e (#t (error (string-append
                                  "The program " (car (option 'mail-program))
                                  " did not start. Refer to docs/mail.md."))))
              (make-process "mail" (option 'mail-program)
                            #:filter %mail-filter
                            #:stderr %mail-stderr
                            #:sentinel %mail-sentinel
                            #:directory 'local)))
      (%mail-request "start" (json-object 'accounts (list->vector params))
                     %mail-reporting))))

;;; Drawing

(define (%mail-builder)
  (let ((parts '()) (faces '()) (size 0))
    (lambda (command . args)
      (cond
       [(eq? command 'emit)
        (let ((text (car args)) (face (cadr args)))
          (when face
            (set! faces (cons (list size (+ size (string-length text)) face) faces)))
          (set! parts (cons text parts))
          (set! size (+ size (string-length text))))]
       [(eq? command 'face)
        (set! faces (cons (list (car args) (cadr args) (caddr args)) faces))]
       [(eq? command 'text) (apply string-append (reverse parts))]
       [(eq? command 'faces) faces]))))

(define (%mail-fill-buffer! builder)
  ;; Makes what a builder holds the text of the current buffer. Point
  ;; stays where it is, for the buffer and for each window that shows it.
  (let* ((text (builder 'text))
         (size (string-length text))
         (own (min (point) size))
         (windows (map (lambda (window) (cons window (min (window-point window) size)))
                       (buffer-windows))))
    (%replace-buffer-text! text)
    (for-each (lambda (face) (add-face! (car face) (cadr face) (caddr face)))
              (builder 'faces))
    (goto-char own)
    (for-each (lambda (window)
                (when (window-live? (car window))
                  (with-selected-window (car window) (goto-char (cdr window)))))
              windows)))

(define (%mail-changed!)
  ;; Draws everything again, once, after what is being handled now.
  (unless %mail-redraw-due
    (set! %mail-redraw-due #t)
    (run-later (lambda ()
                 (set! %mail-redraw-due #f)
                 (%mail-redraw!)))))

(define (%mail-unread)
  ;; How many messages of the inboxes of all accounts are not read.
  (apply +
         (map (lambda (account)
                (apply +
                       (map (lambda (mailbox)
                              (if (equal? (%mail-get mailbox 'role) "inbox")
                                  (json-ref mailbox 'unseen 0)
                                  0))
                            (hash-table-ref %mail-mailboxes (%mail-address account) '()))))
              (option 'mail-accounts))))

(define (%mail-update-mode-line!)
  ;; Says on the mode line how much mail is not read, if there is some
  ;; and the program runs to know it.
  (let ((count (if (and %mail-process (option 'mail-mode-line)) (%mail-unread) 0)))
    (set-global-mode-line-text!
     'mail (and (> count 0) (string-append "Mail " (number->string count))))))

(define (%mail-redraw!)
  (%mail-update-mode-line!)
  (let ((buffers (buffer-list)))
    (when (member %mail-buffer buffers)
      (%mail-draw-mailboxes!))
    (for-each
     (lambda (name)
       (if (member name buffers)
           (%mail-draw-list! name)
           ;; A buffer that was killed shows nothing any more.
           (begin (hash-table-delete! %mail-lists name)
                  (hash-table-delete! %mail-drawn-uids name))))
     (hash-table-keys %mail-lists))))

(define %mail-roles
  ;; The mailboxes that a server says the use of, in the order that they
  ;; are listed in, each with the name that it has here.
  '(("inbox" . "Inbox") ("drafts" . "Drafts") ("sent" . "Sent")
    ("flagged" . "Starred") ("archive" . "Archive") ("junk" . "Spam")
    ("trash" . "Trash") ("all" . "All mail")))

(define (%mail-role-place role)
  ;; Where a role is in the order, and past the end for none.
  (let loop ((roles %mail-roles) (place 0))
    (cond [(null? roles) place]
          [(equal? (car (car roles)) role) place]
          [else (loop (cdr roles) (+ place 1))])))

(define (%mail-mailbox-name mailbox)
  (let ((role (assoc (%mail-get mailbox 'role) %mail-roles)))
    (if role (cdr role) (json-ref mailbox 'name "?"))))

(define (%mail-mailbox-key mailbox)
  ;; What mailboxes are ordered by: those with a role first, in the order
  ;; of the roles, then the others by their full names, so that a mailbox
  ;; is followed by those in it.
  (string-append
   (string (integer->char (+ 48 (%mail-role-place (%mail-get mailbox 'role)))))
   (apply string-append
          (map (lambda (part) (string-append (string-downcase part) "/"))
               (append (%mail-list (json-ref mailbox 'path))
                       (list (json-ref mailbox 'name "")))))))

(define (%mail-sorted-mailboxes mailboxes)
  (sort mailboxes
        (lambda (a b) (string<? (%mail-mailbox-key a) (%mail-mailbox-key b)))))

(define (%mail-state-line address)
  (let* ((state (hash-table-ref %mail-states address #f))
         (what (and state (car state)))
         (note (and state (cdr state))))
    (cond [(equal? what "connecting") "Connecting…"]
          [(equal? what "error") (or note "The account does not work.")]
          [else #f])))

(define (%mail-draw-mailboxes!)
  (let ((builder (%mail-builder))
        (rows '()))
    (define (row! what) (set! rows (cons what rows)))
    (define (line! text face what)
      (builder 'emit text face)
      (builder 'emit "\n" #f)
      (row! what))
    (line! "Mail" 'mail-heading #f)
    (when %mail-note (line! %mail-note 'mail-note #f))
    (for-each
     (lambda (account)
       (let* ((address (%mail-address account))
              (note (%mail-state-line address)))
         (line! "" #f #f)
         (line! address 'mail-heading #f)
         (when note (line! note 'mail-note #f))
         (for-each
          (lambda (mailbox)
            (let* ((unseen (json-ref mailbox 'unseen 0))
                   (depth (length (%mail-list (json-ref mailbox 'path))))
                   (name (string-append (make-string (* 2 depth) #\space)
                                        (%mail-mailbox-name mailbox))))
              (if (eq? (json-ref mailbox 'selectable #t) #f)
                  ;; It holds no messages: it is there for those in it.
                  (line! (string-append "      " name) 'mail-note #f)
                  (begin
                    (builder 'emit (string-pad-left (if (> unseen 0) (number->string unseen) "") 4)
                             'mail-unread)
                    (builder 'emit "  " #f)
                    (line! name (and (> unseen 0) 'mail-unread) (cons address mailbox))))))
          (%mail-sorted-mailboxes (hash-table-ref %mail-mailboxes address '())))))
     (option 'mail-accounts))
    (set! %mail-rows (reverse rows))
    (with-current-buffer %mail-buffer
      (%mail-fill-buffer! builder))))

(define (%mail-cut text width)
  ;; The text in so many columns at most: cut with a mark if it is longer.
  (if (> (string-length text) width)
      (string-append (substring text 0 (- width 1)) "…")
      text))

(define (%mail-clip text width)
  ;; The text in so many columns: cut with a mark, or padded.
  (string-pad-right (%mail-cut text width) width))

(define (%mail-one-line text)
  ;; Text as one line. Who sends a message chooses the names in it, and a
  ;; name with the end of a line in it would make a line of its own: in a
  ;; list, and in the header of an answer, where it could name a file to
  ;; send.
  (string-trim
   (list->string (map (lambda (c) (if (char<? c #\space) #\space c))
                      (string->list text)))))

(define (%mail-person-name person)
  ;; The name of a person as one line, or #f for none.
  (let ((name (%mail-get person 'name)))
    (and (string? name)
         (let ((name (%mail-one-line name)))
           (and (not (string-null? name)) name)))))

(define (%mail-person-address person)
  (%mail-one-line (json-ref person 'address "?")))

(define (%mail-person person)
  (or (%mail-person-name person) (%mail-person-address person)))

(define (%mail-name-in-header name)
  ;; A name as a header has it: between double quotes if it has a
  ;; character that means something in a list of addresses.
  (if (find (lambda (c) (memv c '(#\, #\< #\> #\" #\\ #\: #\; #\@ #\( #\) #\[ #\])))
            (string->list name))
      (string-append
       "\""
       (apply string-append
              (map (lambda (c) (if (memv c '(#\" #\\)) (string #\\ c) (string c)))
                   (string->list name)))
       "\"")
      name))

(define (%mail-people people)
  (let loop ((rest (%mail-list people)) (out ""))
    (cond [(null? rest) out]
          [else (loop (cdr rest)
                      (string-append out (if (string-null? out) "" ", ")
                                     (%mail-person (car rest))))])))

(define (%mail-addresses people)
  ;; As a header has them: the name and the address of each.
  (let loop ((rest (%mail-list people)) (out ""))
    (cond [(null? rest) out]
          [else
           (let* ((person (car rest))
                  (name (%mail-person-name person))
                  (address (%mail-person-address person)))
             (loop (cdr rest)
                   (string-append out (if (string-null? out) "" ", ")
                                  (if name
                                      (string-append (%mail-name-in-header name)
                                                     " <" address ">")
                                      address))))])))

(define (%mail-people-file)
  ;; The file that the known people are kept in, or #f for none.
  (let ((file (option 'mail-people-file)))
    (cond [(eq? file 'state)
           (string-append (or (getenv "XDG_STATE_HOME") (expand-file-name "~/.local/state"))
                          "/amacs/mail-people")]
          [(string? file) (expand-file-name file)]
          [else #f])))

(define (%mail-load-people!)
  ;; Reads the people that were kept, once: those that are known already
  ;; stay as they are.
  (let ((file (%mail-people-file)))
    (when (and file (not %mail-people-read) (file-exists? file))
      (guard (e (#t #f))
        (for-each
         (lambda (line)
           (let ((key (string-downcase (%mail-bare-address line))))
             (unless (or (string-null? key) (hash-table-contains? %mail-people-known key))
               (hash-table-set! %mail-people-known key (string-trim line)))))
         (string-split (read-file file) "\n"))))
    (set! %mail-people-read #t)))

(define (%mail-save-people!)
  ;; Writes the known people to their file, one on each line, as a header
  ;; has them.
  (set! %mail-people-save-due #f)
  (let ((file (%mail-people-file)))
    (when file
      (guard (e (#t (log-message "mail: the known addresses cannot be kept")))
        (make-directory (file-name-directory file))
        (write-file file
                    (apply string-append
                           (map (lambda (person) (string-append person "\n"))
                                (sort (hash-table-values %mail-people-known) string<?))))))))

(define (%mail-note-people! messages)
  ;; Keeps who some messages are from and to, to choose an address from.
  (%mail-note-people-of! messages)
  (when (and %mail-people-changed (not %mail-people-save-due))
    (set! %mail-people-changed #f)
    (set! %mail-people-save-due #t)
    (run-later %mail-save-people!)))

(define (%mail-note-people-of! messages)
  (for-each
   (lambda (message)
     (for-each
      (lambda (key)
        (for-each
         (lambda (person)
           (let ((address (json-ref person 'address "")))
             ;; A name that is known is not lost to a later message that
             ;; has the address alone.
             (when (and (not (string-null? address))
                        (or (%mail-get person 'name)
                            (not (hash-table-contains? %mail-people-known
                                                       (string-downcase address)))))
               (let ((key (string-downcase address))
                     (known (%mail-addresses (vector person))))
                 (unless (equal? (hash-table-ref %mail-people-known key #f) known)
                   (hash-table-set! %mail-people-known key known)
                   (set! %mail-people-changed #t))))))
         (%mail-list (json-ref message key))))
      '(from to cc)))
   messages))

(define (%mail-date seconds)
  (if (and (number? seconds) (> seconds 0))
      (format-time seconds "%Y-%m-%d %H:%M")
      "                "))

(define (%mail-flags message)
  ;; A letter for what there is to say of a message, in two columns.
  (string-append
   (cond [(eq? (json-ref message 'flagged) #t) "*"]
         [else " "])
   (cond [(eq? (json-ref message 'answered) #t) "r"]
         [else " "])))

(define (%mail-threaded messages)
  ;; The messages as threads: a list of pairs of how deep a message is
  ;; under the first of its talk, and the message. A message is under the
  ;; nearest one that it says it answers and that is here. Messages of a
  ;; talk whose start is not here are under the oldest of them. The talk
  ;; with the newest message is first, and in a talk the oldest answer.
  (let ((by-id (make-hash-table))
        (starts (make-hash-table))
        (above (make-hash-table))
        (under (make-hash-table)))
    (define (key message) (%mail-key message))
    (define (uid message) (json-ref message 'uid))
    (define (date message) (json-ref message 'date 0))
    (define (in? message other)
      ;; Whether `other` is the message or under it: then the message
      ;; cannot go under `other`.
      (let loop ((at other) (steps 0))
        (cond [(not at) #f]
              [(equal? (key at) (key message)) #t]
              [(> steps 1000) #t]
              [else (loop (hash-table-ref above (key at) #f) (+ steps 1))])))
    (define (newest message)
      (fold (lambda (child most) (max most (newest child)))
            (date message)
            (hash-table-ref under (key message) '())))
    (define (walk message depth)
      (cons (cons depth message)
            (append-map (lambda (child) (walk child (+ depth 1)))
                        (reverse (hash-table-ref under (key message) '())))))
    (let ((oldest-first
           (sort messages
                 (lambda (a b)
                   (or (< (date a) (date b))
                       (and (= (date a) (date b)) (< (uid a) (uid b))))))))
      (for-each
       (lambda (message)
         (let ((id (%mail-get message 'message_id)))
           (when (and id (not (hash-table-contains? by-id id)))
             (hash-table-set! by-id id message))))
       oldest-first)
      (for-each
       (lambda (message)
         (let* ((talk (%mail-list (json-ref message 'references)))
                (answered
                 (let loop ((rest (reverse talk)))
                   (and (pair? rest)
                        (let ((other (hash-table-ref by-id (car rest) #f)))
                          (if (and other (not (in? message other)))
                              other
                              (loop (cdr rest)))))))
                (parent
                 (or answered
                     (and (pair? talk)
                          (or (hash-table-ref starts (car talk) #f)
                              (begin (hash-table-set! starts (car talk) message) #f))))))
           (when parent
             (hash-table-set! above (key message) parent)
             (hash-table-set! under (key parent)
                              (cons message (hash-table-ref under (key parent) '()))))))
       oldest-first)
      (append-map
       (lambda (root) (walk (cdr root) 0))
       (sort (map (lambda (message) (cons (newest message) message))
                  (filter (lambda (message) (not (hash-table-contains? above (key message))))
                          messages))
             (lambda (a b) (> (car a) (car b))))))))

(define (%mail-related-in all main)
  ;; Of the messages that are only there for the threads, those that are
  ;; of a talk of the others: that answer one of them, that one of them
  ;; answers, or that answer what one of them answers. One that is among
  ;; the others too, in a mailbox with all the mail, is left out.
  (let ((ids (make-hash-table))
        (named (make-hash-table)))
    (for-each
     (lambda (message)
       (let ((id (%mail-get message 'message_id)))
         (when id (hash-table-set! ids id #t)))
       (for-each (lambda (other) (hash-table-set! named other #t))
                 (%mail-list (json-ref message 'references))))
     main)
    (filter
     (lambda (message)
       (let ((id (or (%mail-get message 'message_id) "")))
         (and (json-ref message 'related #f)
              (not (hash-table-contains? ids id))
              (or (hash-table-contains? named id)
                  (find (lambda (other)
                          (or (hash-table-contains? ids other)
                              (hash-table-contains? named other)))
                        (%mail-list (json-ref message 'references)))))))
     all)))

(define (%mail-list-rows view)
  ;; What each line of a list is, from the first: a pair of how deep the
  ;; message is in its thread, and the message.
  (let ((main (%mail-main-messages view)))
    (if (option 'mail-threads)
        (%mail-threaded (append main (%mail-related-in (mail-list-messages view) main)))
        (map (lambda (message) (cons 0 message)) main))))

(define (%mail-merged view messages)
  ;; The messages of a list in its order: as the server gave them, or,
  ;; when they are of several mailboxes, the newest first.
  (if (> (length (%mail-main-sources view)) 1)
      (sort messages (lambda (a b) (> (json-ref a 'date 0) (json-ref b 'date 0))))
      messages))

(define (%mail-shown-messages view)
  ;; The messages of a list in the order of its lines.
  (map cdr (%mail-list-rows view)))

(define (%mail-draw-list! name)
  (let* ((view (hash-table-ref %mail-lists name #f))
         (builder (%mail-builder))
         ;; A message is one line: what it is about gets the columns
         ;; that the window has left.
         (room (max 20 (- (window-width) 1 2 1 16 2 20 2))))
    (when view
      (for-each
       (lambda (row)
         (let* ((message (cdr row))
                (depth (car row))
                (mark (if (> depth 0)
                          (string-append (make-string (* 2 (- depth 1)) #\space) "└ ")
                          ""))
                (face (and (eq? (json-ref message 'seen) #f) 'mail-unread)))
           (builder 'emit (%mail-flags message) 'mail-flag)
           (builder 'emit " " #f)
           (builder 'emit (%mail-date (json-ref message 'date 0)) 'mail-date)
           (builder 'emit "  " #f)
           (builder 'emit (%mail-clip (%mail-people (json-ref message 'from)) 20)
                    (or face 'mail-sender))
           (builder 'emit "  " #f)
           (builder 'emit mark 'mail-note)
           (builder 'emit (let ((subject (json-ref message 'subject ""))
                                (room (max 10 (- room (string-length mark)))))
                            (if (string-null? subject) "(no subject)" (%mail-cut subject room)))
                    face)
           (builder 'emit "\n" #f)))
       (%mail-list-rows view))
      (builder 'emit
               (cond [(%mail-list-loading? view)
                      (if (mail-list-query view) "Searching…" "Getting the messages…")]
                     [(and (null? (%mail-main-messages view)) (mail-list-query view))
                      (string-append (if (> (length (%mail-main-sources view)) 1)
                                         "No message of your accounts has “"
                                         "No message of this mailbox has “")
                                     (mail-list-query view) "”.")]
                     [(null? (%mail-main-messages view)) "There are no messages here."]
                     [(%mail-list-more? view)
                      (string-append "There are earlier messages: > shows more. "
                                     (number->string (length (%mail-main-messages view)))
                                     " of " (number->string (%mail-list-total view)) ".")]
                     [else ""])
               'mail-note)
      (with-current-buffer name
        ;; Point stays on its message when the lines change places: mail
        ;; that comes is put above it, and a command for the line must
        ;; not be for another message then.
        (let* ((old (hash-table-ref %mail-drawn-uids name '()))
               (new (map %mail-key (%mail-shown-messages view)))
               (line-of (lambda (position)
                          (let* ((row (- (line-number-at-pos position) 1))
                                 (uid (and (< row (length old)) (list-ref old row)))
                                 (now (and uid (list-index (lambda (other) (equal? other uid))
                                                           new))))
                            (and now (not (= now row)) (+ now 1)))))
               (own (line-of (point)))
               (windows (map (lambda (window) (cons window (line-of (window-point window))))
                             (buffer-windows))))
          (%mail-fill-buffer! builder)
          (hash-table-set! %mail-drawn-uids name new)
          (when own (goto-line own))
          (for-each (lambda (window)
                      (when (and (cdr window) (window-live? (car window)))
                        (with-selected-window (car window) (goto-line (cdr window)))))
                    windows))))))

;;; Commands

(define-major-mode mail-mode special-mode "Mail"
  "Major mode of the list of mailboxes of your mail accounts. Before each
mailbox is the number of its messages that are not read. RET shows the
messages of the mailbox of the line, j those of a mailbox that is asked
for, s those that have some words, and g asks the servers for the
mailboxes again.")

(define-major-mode mail-list-mode special-mode "Mail-List"
  "Major mode of the messages of a mailbox, the newest first: the time, who
it is from and what it is about. A message that is not read is bold; * is
one that is starred and r one that is answered. C writes a message, R
answers the message of the line, W answers all that it went to, F sends
it on, and E goes on with a draft. RET shows the message of
the line, > lists earlier messages, g asks the server again, j goes to a
mailbox that is asked for and q to the list of mailboxes. These are for the
message of the line, or for those of the region, and are the keys of mu4e:
! and u mark as read and as not read, + puts a star on and - takes it off,
r moves to the archive, d to the trash, S to the spam, and m to a mailbox
that is asked for. An answer is under the message that it answers, after
a mark; P changes whether that is so. s lists the messages of the mailbox
that have some words, and / those of all accounts.")

(define-major-mode mail-message-mode special-mode "Mail-Message"
  "Major mode of one message of mail: who it is from and to, and what it
says. R answers it, W answers all that it went to, F sends it on and C
writes a new message. n and p show the message after and before it in the
list, and q goes back to the list. u marks the message as not read, + puts a star on it and
- takes it off, and r, d, S and m move it to the archive, the trash, the
spam or a mailbox that is asked for, and show the next one. A message
that is HTML only is laid out as text, and h changes between the HTML and
the plain text of one that has both. TAB goes to the next link or file and
RET opens the one at point; o opens a file that came with the message and
e saves it.")

;; The lines of the lists are things that are pressed, not text.
(add-hook! 'mail-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))
(add-hook! 'mail-list-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))

(define (%mail-row)
  ;; The number of the line that point is on, from 0.
  (let ((before (buffer-substring 0 (point))))
    (length (filter (lambda (c) (char=? c #\newline)) (string->list before)))))

(define-command (mail)
  "Show the list of mailboxes of your mail accounts, and start the program
that speaks to the mail servers if it does not run. The mail-accounts
option says what the accounts are."
  (unless %mail-process (%mail-start!))
  (switch-to-buffer %mail-buffer)
  (unless (eq? (major-mode) 'mail-mode) (mail-mode))
  (%mail-draw-mailboxes!))

(define-command (mail-refresh)
  "Ask the servers for the mailboxes again, with how many messages each
has."
  (unless %mail-process (%mail-start!))
  (for-each
   (lambda (account)
     (%mail-request "mailboxes" (json-object 'account (%mail-address account))
                    %mail-reporting))
   (option 'mail-accounts)))

(define-command (mail-quit)
  "Stop the program that speaks to the mail servers. The buffers stay."
  (when %mail-process
    (process-send-eof %mail-process)))

(define (%mail-mailbox-label mailbox)
  ;; The name of a mailbox with those that it is in before it.
  (apply string-append
         (append (map (lambda (part) (string-append part "/"))
                      (%mail-list (json-ref mailbox 'path)))
                 (list (%mail-mailbox-name mailbox)))))

(define (%mail-list-buffer address mailbox #:optional (query #f))
  (string-append "*mail: " address " / " (%mail-mailbox-label mailbox)
                 (if query (string-append ": " query) "") "*"))

(define (%mail-load! name more? #:optional (wanted? (lambda (source) #t)))
  ;; Asks for messages of the list of a buffer, from each place that it
  ;; has them from, or from those that `wanted?` says: the newest, or with
  ;; `more?` those before the ones that are there, which are added after
  ;; them.
  (let ((view (hash-table-ref %mail-lists name #f)))
    (when (and view (not (%mail-list-loading? view)))
      (unless %mail-process (error "Mail is not running. Use M-x mail."))
      (for-each
       (lambda (source)
         (let* ((address (mail-source-account source))
                (id (json-ref (mail-source-mailbox source) 'id))
                (related (mail-source-related? source))
                (of-source? (lambda (message)
                              (and (equal? (json-ref message 'account #f) address)
                                   (equal? (json-ref message 'mailbox #f) id))))
                ;; Before the earliest that is here, which the lowest
                ;; uid is.
                (before (and more?
                             (let ((uids (%mail-uids (filter of-source?
                                                             (mail-list-messages view)))))
                               (and (pair? uids) (apply min uids))))))
           (when (and (wanted? source)
                      (or (not more?) (and before (mail-source-more? source))))
             (%mail-source-set-loading! source #t)
             (%mail-request
              (if (mail-list-query view) "search" "messages")
              (apply json-object
                     'account address
                     'mailbox id
                     'count (option 'mail-page)
                     (append (if (mail-list-query view) (list 'query (mail-list-query view)) '())
                             (if before (list 'before before) '())))
              (lambda (result problem)
                (%mail-source-set-loading! source #f)
                (if problem
                    (%mail-report problem)
                    (let ((messages (map (lambda (message)
                                           (%mail-tagged message address id related))
                                         (%mail-list (json-ref result 'messages)))))
                      (%mail-note-people! messages)
                      (%mail-list-set-messages!
                       view
                       (%mail-merged
                        view
                        (append (if more?
                                    (mail-list-messages view)
                                    (filter (lambda (message) (not (of-source? message)))
                                            (mail-list-messages view)))
                                messages)))
                      (%mail-source-set-total! source (json-ref result 'total 0))
                      (%mail-source-set-more! source (eq? (json-ref result 'more) #t))))
                (%mail-changed!))))))
       (mail-list-sources view))
      (%mail-changed!))))

(define (%mail-load-sent! address)
  ;; Asks for what an account sent again, for the lists that have it in
  ;; their threads: a message was sent.
  (when %mail-process
    (for-each
     (lambda (name)
       (%mail-load! name #f
                    (lambda (source)
                      (and (mail-source-related? source)
                           (equal? (mail-source-account source) address)))))
     (hash-table-keys %mail-lists))))

(define-command (mail-open-mailbox)
  "Show the messages of the mailbox of the line."
  (let ((row (%mail-row)))
    (let ((what (and (< row (length %mail-rows)) (list-ref %mail-rows row))))
      (unless what (error "There is no mailbox on this line."))
      (%mail-open-list! (car what) (cdr what)))))

(define (%mail-sources address mailbox query)
  ;; The places that the list of a mailbox has its messages from: the
  ;; mailbox, and for the threads the one for sent mail, unless the mailbox
  ;; is one that has what was sent or that no answers are looked for in.
  (cons (%make-mail-source address mailbox #f #f 0 #f)
        (let ((sent (and (not query)
                         (option 'mail-threads-sent)
                         (not (member (%mail-get mailbox 'role)
                                      '("sent" "drafts" "all" "trash" "junk")))
                         (guard (e (#t #f)) (%mail-mailbox-of-role address "sent")))))
          (if (and sent (not (equal? (json-ref sent 'id) (json-ref mailbox 'id))))
              (list (%make-mail-source address sent #t #f 0 #f))
              '()))))

(define (%mail-open-list! address mailbox #:optional (query #f))
  ;; Shows the messages of a mailbox of an account, in its buffer: all,
  ;; or those that a search finds.
  (let ((name (%mail-list-buffer address mailbox query)))
    ;; Two mailboxes can have one name here, as a mailbox that is named
    ;; Trash and the one that is the trash: the buffer is of the one that
    ;; was asked for last.
    (let ((old (hash-table-ref %mail-lists name #f)))
      (unless (and old (equal? (json-ref (mail-list-mailbox old) 'id)
                               (json-ref mailbox 'id)))
        (hash-table-set! %mail-lists name
                         (%make-mail-list address mailbox query '()
                                          (%mail-sources address mailbox query)))))
    (switch-to-buffer name)
    (unless (eq? (major-mode) 'mail-list-mode) (mail-list-mode))
    (%mail-load! name #f)))

(define (%mail-current-list)
  (or (hash-table-ref %mail-lists (buffer-name) #f)
      (error "There is no list of messages here.")))

(define-command (mail-list-refresh)
  "Ask the server for the newest messages of the mailbox again."
  (%mail-current-list)
  (%mail-load! (buffer-name) #f))

(define-command (mail-list-more)
  "List earlier messages of the mailbox, after the ones that are there."
  (let ((view (%mail-current-list)))
    (if (%mail-list-more? view)
        (%mail-load! (buffer-name) #t)
        (message "There are no earlier messages."))))

(define-command (mail-toggle-threads)
  "Show the answers to a message under it, as a thread, or stop doing so:
this changes the mail-threads option."
  (set-option! 'mail-threads (not (option 'mail-threads)))
  (%mail-redraw!)
  (message (if (option 'mail-threads)
               "Answers are shown under their messages."
               "The messages are in the order in which they came.")))

;;; Changing messages

(define (%mail-with message key value)
  ;; The message with another value for a key.
  (let loop ((rest message) (out '()) (found #f))
    (cond [(null? rest)
           (reverse (if found out (cons (cons key value) out)))]
          [(eq? (car (car rest)) key) (loop (cdr rest) (cons (cons key value) out) #t)]
          [else (loop (cdr rest) (cons (car rest) out) found)])))

(define (%mail-selected)
  ;; What a command is for, as a pair of the buffer of a list and
  ;; messages of it: in a list those of the lines of the region, if it is
  ;; active, or the one of the line of point; in a message that message.
  (cond
   [(equal? (buffer-name) %mail-message-buffer)
    (unless %mail-shown (error "No message is shown."))
    (let* ((view (or (hash-table-ref %mail-lists (car %mail-shown) #f)
                     (error "The list of this message is not there any more.")))
           (found (filter (lambda (message) (equal? (%mail-key message) (cdr %mail-shown)))
                          (mail-list-messages view))))
      (cons (car %mail-shown) found))]
   [else
    (let* ((view (%mail-current-list))
           (messages (%mail-shown-messages view))
           (count (length messages)))
      (cons
       (buffer-name)
       (if (region-active?)
           (let* ((start (min (mark) (point)))
                  (end (max (mark) (point)))
                  (first (- (line-number-at-pos start) 1))
                  (last (- (line-number-at-pos end) 1
                           (if (and (> end start) (= end (line-beginning-position end))) 1 0))))
             (deactivate-mark!)
             (let loop ((line last) (out '()))
               (if (< line first)
                   out
                   (loop (- line 1)
                         (if (< line count) (cons (list-ref messages line) out) out)))))
           (let ((row (%mail-row)))
             (if (< row count) (list (list-ref messages row)) '())))))]))

(define (%mail-uids messages)
  (map (lambda (message) (json-ref message 'uid)) messages))

(define (%mail-in? message address id uids)
  ;; Whether a message is one of those with some uids of a mailbox.
  (and (equal? (json-ref message 'account #f) address)
       (equal? (json-ref message 'mailbox #f) id)
       (member (json-ref message 'uid) uids)
       #t))

(define (%mail-grouped messages)
  ;; Messages by the mailbox that each is in, for a request that names
  ;; one mailbox: lists of the address of the account, the id of the
  ;; mailbox and the uids.
  (let loop ((rest messages) (out '()))
    (if (null? rest)
        (reverse out)
        (let* ((message (car rest))
               (address (json-ref message 'account #f))
               (id (json-ref message 'mailbox #f))
               (uid (json-ref message 'uid))
               (found (find (lambda (group)
                              (and (equal? (car group) address) (equal? (cadr group) id)))
                            out)))
          (loop (cdr rest)
                (if found
                    (map (lambda (group)
                           (if (eq? group found)
                               (list address id (append (caddr group) (list uid)))
                               group))
                         out)
                    (cons (list address id (list uid)) out)))))))

(define (%mail-set-in-lists! address id uids key value)
  ;; Gives messages of a mailbox another value for a key, in each list
  ;; that shows them.
  (for-each
   (lambda (view)
     (%mail-list-set-messages!
      view
      (map (lambda (message)
             (if (%mail-in? message address id uids)
                 (%mail-with message key value)
                 message))
           (mail-list-messages view))))
   (hash-table-values %mail-lists))
  (%mail-changed!))

(define (%mail-drop-from-lists! address id uids)
  ;; Takes messages of a mailbox out of each list that shows them.
  (for-each
   (lambda (view)
     (let* ((all (mail-list-messages view))
            (kept (filter (lambda (message) (not (%mail-in? message address id uids))) all))
            (gone (- (length all) (length kept))))
       (%mail-list-set-messages! view kept)
       (for-each
        (lambda (source)
          (when (and (equal? (mail-source-account source) address)
                     (equal? (json-ref (mail-source-mailbox source) 'id) id))
            (%mail-source-set-total! source (max 0 (- (mail-source-total source) gone)))))
        (mail-list-sources view))))
   (hash-table-values %mail-lists))
  (%mail-changed!))

(define (%mail-flag! key value)
  ;; Says of the selected messages that they are read or starred, or not,
  ;; on the server, and then in the lists.
  (let* ((selected (%mail-selected))
         (groups (%mail-grouped (cdr selected)))
         (flagged? (eq? key 'flagged)))
    (when (null? groups) (error "There is no message on this line."))
    (for-each
     (lambda (group)
       (let ((address (car group)) (id (cadr group)) (uids (caddr group)))
         (%mail-request
          "flag"
          (json-object 'account address
                       'mailbox id
                       'uids (list->vector uids)
                       (if flagged? 'flagged 'seen) value)
          (lambda (result problem)
            (if problem
                (%mail-report problem)
                (%mail-set-in-lists! address id uids key value))))))
     groups)
    ;; On to the next line, as after reading one.
    (when (and (hash-table-contains? %mail-lists (buffer-name)) (= (length (cdr selected)) 1))
      (goto-line (+ (line-number-at-pos) 1)))))

(define-command (mail-mark-read)
  "Mark the message of the line, or those of the region, as read."
  (%mail-flag! 'seen #t))

(define-command (mail-mark-unread)
  "Mark the message, or those of the region, as not read."
  (%mail-flag! 'seen #f))

(define-command (mail-star)
  "Put a star on the message, or on those of the region."
  (%mail-flag! 'flagged #t))

(define-command (mail-unstar)
  "Take the star off the message, or off those of the region."
  (%mail-flag! 'flagged #f))

(define (%mail-mailbox-of-role address role)
  ;; The mailbox of an account that the server says is for something.
  (let loop ((rest (hash-table-ref %mail-mailboxes address '())))
    (cond [(null? rest)
           (error (string-append "The account " address " has no mailbox for that."))]
          [(equal? (%mail-get (car rest) 'role) role) (car rest)]
          [else (loop (cdr rest))])))

(define (%mail-move! target)
  ;; Moves the selected messages to a mailbox of their account, which
  ;; `target` gives for the address of the account.
  (let* ((selected (%mail-selected))
         (name (car selected))
         (view (hash-table-ref %mail-lists name #f))
         (groups (%mail-grouped (cdr selected)))
         (in-message? (equal? (buffer-name) %mail-message-buffer)))
    (when (null? groups) (error "There is no message on this line."))
    (let* (;; Where each goes is known before one is moved.
           (places (map (lambda (group) (target (car group))) groups))
           ;; The one to show when the shown one is gone: the next of the
           ;; list, or the one before it.
           (after (and in-message?
                       (let loop ((rest (%mail-shown-messages view)) (before #f))
                         (cond [(null? rest) before]
                               [(equal? (%mail-key (car rest)) (cdr %mail-shown))
                                (if (pair? (cdr rest)) (cadr rest) before)]
                               [else (loop (cdr rest) (car rest))])))))
      (for-each
       (lambda (group to)
         (let ((address (car group)) (id (cadr group)) (uids (caddr group)))
           (%mail-request
            "move"
            (json-object 'account address
                         'mailbox id
                         'uids (list->vector uids)
                         'to (json-ref to 'id))
            (lambda (result problem)
              (if problem
                  (%mail-report problem)
                  (begin
                    (%mail-drop-from-lists! address id uids)
                    (message (string-append
                              (if (= (length uids) 1)
                                  "Moved the message to "
                                  (string-append "Moved " (number->string (length uids))
                                                 " messages to "))
                              (%mail-mailbox-name to) "."))
                    (when (and in-message? (equal? (buffer-name) %mail-message-buffer))
                      (if after
                          (%mail-show-message! name after)
                          (mail-back-to-list)))))))))
       groups places))))

(define-command (mail-archive)
  "Move the message, or those of the region, to the archive."
  (%mail-move! (lambda (address) (%mail-mailbox-of-role address "archive"))))

(define-command (mail-trash)
  "Move the message, or those of the region, to the trash."
  (%mail-move! (lambda (address) (%mail-mailbox-of-role address "trash"))))

(define-command (mail-junk)
  "Move the message, or those of the region, to the spam."
  (%mail-move! (lambda (address) (%mail-mailbox-of-role address "junk"))))

(define (%mail-read-mailbox prompt address)
  ;; A mailbox of an account that holds messages, chosen by its name.
  (let* ((mailboxes (filter (lambda (mailbox) (not (eq? (json-ref mailbox 'selectable #t) #f)))
                            (%mail-sorted-mailboxes
                             (hash-table-ref %mail-mailboxes address '()))))
         (label %mail-mailbox-label)
         (chosen (string-trim
                  (completing-read prompt (map label mailboxes) 'mail-mailbox))))
    (let loop ((rest mailboxes))
      (cond [(null? rest) (error (string-append "There is no mailbox " chosen "."))]
            [(equal? (label (car rest)) chosen) (car rest)]
            [else (loop (cdr rest))]))))

(define-command (mail-move)
  "Move the message, or those of the region, to a mailbox that is asked
for."
  (%mail-move! (lambda (address) (%mail-read-mailbox "Move to mailbox: " address))))

(define (%mail-account-at-point)
  ;; In a list or a message: the address of the account of the message of
  ;; the line or of the shown message, or else of the list. #f elsewhere.
  (cond
   [(hash-table-ref %mail-lists (buffer-name) #f)
    => (lambda (view)
         (let ((messages (%mail-shown-messages view))
               (row (%mail-row)))
           (or (and (< row (length messages))
                    (json-ref (list-ref messages row) 'account #f))
               (mail-list-account view))))]
   [(and (equal? (buffer-name) %mail-message-buffer) %mail-shown-message)
    (json-ref %mail-shown-message 'account #f)]
   [else #f]))

(define (%mail-account-here)
  ;; The address of the account that a command in this buffer is for: the
  ;; one of the list or of the message, or in the list of mailboxes the
  ;; one that the line is under.
  (cond
   [(%mail-account-at-point)]
   [else
    ;; The account of the nearest mailbox at or before the line, or
    ;; else the first account.
    (let* ((row (%mail-row))
           ;; The lines up to this one, the nearest first.
           (before (if (< row (length %mail-rows))
                       (list-tail (reverse %mail-rows)
                                  (- (length %mail-rows) row 1))
                       (reverse %mail-rows)))
           (found (filter pair? before)))
      (cond [(pair? found) (car (car found))]
            [(pair? (option 'mail-accounts)) (%mail-address (car (option 'mail-accounts)))]
            [else (error "There are no mail accounts.")]))]))

(define-command (mail-jump)
  "Show the messages of a mailbox that is asked for: one of the account
of this list or of this message, or in the list of mailboxes of the
account that the line is under."
  (let ((address (%mail-account-here)))
    (%mail-open-list! address (%mail-read-mailbox "Go to mailbox: " address))))

(define (%mail-mailbox-here)
  ;; The mailbox that a search in this buffer is of, as a pair of the
  ;; address of its account and the mailbox: the one of the list or of the
  ;; message; in the list of mailboxes the one of the line, or else the
  ;; one with all the mail of the account that the line is under, or its
  ;; inbox.
  (cond
   [(hash-table-ref %mail-lists (buffer-name) #f)
    => (lambda (view) (cons (mail-list-account view) (mail-list-mailbox view)))]
   [(and (equal? (buffer-name) %mail-message-buffer) %mail-shown
         (hash-table-ref %mail-lists (car %mail-shown) #f))
    => (lambda (view) (cons (mail-list-account view) (mail-list-mailbox view)))]
   [(let ((row (%mail-row)))
      (and (equal? (buffer-name) %mail-buffer)
           (< row (length %mail-rows))
           (list-ref %mail-rows row)))]
   [else
    (let ((address (%mail-account-here)))
      (cons address
            (guard (e (#t (%mail-mailbox-of-role address "inbox")))
              (%mail-mailbox-of-role address "all"))))]))

(define-command (mail-search)
  "List the messages of a mailbox that have some words, which are asked
for: of the mailbox of this list or of the line, or else of all the mail
of the account. All the words must be in a message, in any part of it.
Words between double quotes are looked for as they are. A word after
from:, to:, cc:, subject: or body: is looked for there only, and is:unread,
is:read, is:starred and is:answered ask for such messages. The server does
the search, and some look in a message as it was sent: those do not find
all words with letters such as å."
  (unless %mail-process (%mail-start!))
  (let* ((where (%mail-mailbox-here))
         (query (string-trim
                 (read-string (string-append "Search " (%mail-mailbox-name (cdr where)) ": ")))))
    (when (string-null? query) (error "Write what to search for."))
    (%mail-open-list! (car where) (cdr where) query)))

(define-command (mail-search-all)
  "List the messages of all your accounts that have some words, which are
asked for, the newest first: of the mailbox with all the mail of each
account, or of its inbox if it has no such mailbox. The words are as those
of mail-search."
  (unless %mail-process (%mail-start!))
  (let ((query (string-trim (read-string "Search all accounts: "))))
    (when (string-null? query) (error "Write what to search for."))
    (let* ((sources
            (filter (lambda (source) source)
                    (map (lambda (account)
                           (let ((address (%mail-address account)))
                             (guard (e (#t #f))
                               (%make-mail-source
                                address
                                (guard (e (#t (%mail-mailbox-of-role address "inbox")))
                                  (%mail-mailbox-of-role address "all"))
                                #f #f 0 #f))))
                         (option 'mail-accounts))))
           (name (string-append "*mail: all accounts: " query "*")))
      (when (null? sources)
        (error "The mailboxes of your accounts are not known yet."))
      (hash-table-set! %mail-lists name
                       (%make-mail-list (mail-source-account (car sources))
                                        (mail-source-mailbox (car sources))
                                        query '() sources))
      (switch-to-buffer name)
      (unless (eq? (major-mode) 'mail-list-mode) (mail-list-mode))
      (%mail-load! name #f))))

(define (%mail-show-message! name message)
  ;; Shows a message of the list of a buffer.
  (let ((address (json-ref message 'account #f))
        (id (json-ref message 'mailbox #f))
        (uid (json-ref message 'uid))
        (key (%mail-key message)))
    (unless (hash-table-ref %mail-lists name #f)
      (error "The list of this message is not there any more."))
    (%mail-request
     "message"
     (json-object 'account address 'mailbox id 'uid uid)
     (lambda (result problem)
       (cond
        [problem (%mail-report problem)]
        ;; The answer came after the user went on to something else:
        ;; the message does not take the window from that.
        [(not (member (buffer-name) (list name %mail-message-buffer))) #f]
        [else
         (set! %mail-shown (cons name key))
         (%mail-draw-message! (%mail-tagged result address id #f))
         ;; It is read now, here and on the server.
         (when (and (option 'mail-mark-read) (eq? (json-ref result 'seen) #f))
           (%mail-request
            "flag"
            (json-object 'account address 'mailbox id 'uids (vector uid) 'seen #t)
            (lambda (result problem)
              (if problem
                  (%mail-report problem)
                  (%mail-set-in-lists! address id (list uid) 'seen #t)))))])))))

(define (%mail-html mail)
  ;; The HTML of a message, or #f.
  (let ((html (%mail-get mail 'html)))
    (and (string? html) html)))

(define (%mail-text mail)
  ;; What a message says, as text: its plain text, or that of its HTML.
  (let ((text (json-ref mail 'text ""))
        (html (%mail-html mail)))
    (if (and (string-null? text) html)
        (string-trim (car (html-render html 72)))
        text)))

(define (%mail-link-allowed? target)
  ;; Whether a link of the HTML of a message is one that is followed.
  (let ((target (string-downcase (string-trim target))))
    (find (lambda (scheme) (string-prefix? scheme target))
          '("http://" "https://" "mailto:" "cid:"))))

(define (%mail-draw-message! mail #:optional (html? 'choose))
  ;; Shows a message: as HTML if that is asked, and if nothing is asked
  ;; when it has no plain text or the mail-prefer-html option says so.
  (set! %mail-shown-message mail)
  (switch-to-buffer %mail-message-buffer)
  (unless (eq? (major-mode) 'mail-message-mode) (mail-message-mode))
  (let* ((builder (%mail-builder))
         (links '())
         (html (%mail-html mail))
         (text (json-ref mail 'text ""))
         (html? (and html
                     (if (eq? html? 'choose)
                         (or (string-null? text) (option 'mail-prefer-html))
                         html?))))
    (define (header! name value)
      (unless (string-null? value)
        (builder 'emit (string-append name ": ") 'mail-header)
        (builder 'emit (string-append value "\n") #f)))
    (define (size) (string-length (builder 'text)))
    (header! "From" (%mail-addresses (json-ref mail 'from)))
    (header! "To" (%mail-addresses (json-ref mail 'to)))
    (header! "Cc" (%mail-addresses (json-ref mail 'cc)))
    (header! "Date" (string-trim (%mail-date (json-ref mail 'date 0))))
    (header! "Subject" (json-ref mail 'subject ""))
    (let loop ((files (%mail-list (json-ref mail 'attachments))) (index 0))
      (when (pair? files)
        (let ((file (car files)))
          (builder 'emit "File: " 'mail-header)
          ;; The name is a link that opens the file.
          (let ((start (size)))
            (builder 'emit (json-ref file 'name "?") 'feeds-link)
            (set! links (cons (list start (size)
                                    (string-append "mail-file:" (number->string index)))
                              links)))
          (builder 'emit (string-append "  (" (json-ref file 'kind "") ", "
                                        (number->string (json-ref file 'size 0)) " bytes)\n")
                   'mail-note))
        (loop (cdr files) (+ index 1))))
    (builder 'emit "\n" #f)
    (cond
     [html?
      (let ((offset (size))
            (body (html-render html (max 20 (min 100 (- (window-width) 2))))))
        (builder 'emit (car body) #f)
        (for-each (lambda (span) (builder 'face (+ offset (car span)) (+ offset (cadr span))
                                          (caddr span)))
                  (cadr body))
        ;; Who sent the message chose where its links go: only those to
        ;; the web, to an address of mail and to a picture of the message
        ;; are links here. One that names a file, a host or a file of the
        ;; message stays text.
        (set! links
              (append (reverse (map (lambda (link)
                                      (list (+ offset (car link)) (+ offset (cadr link))
                                            (caddr link)))
                                    (filter (lambda (link) (%mail-link-allowed? (caddr link)))
                                            (caddr body))))
                      links)))]
     [else
      (builder 'emit (if (string-null? text) "(The message has no text.)" text)
               (and (string-null? text) 'mail-note))
      (builder 'emit "\n" #f)])
    (set! %mail-shown-html html?)
    (set! %mail-shown-links (reverse links))
    (set! %mail-drawn (+ %mail-drawn 1))
    (%replace-buffer-text! (builder 'text))
    (clear-faces!)
    (for-each (lambda (face) (add-face! (car face) (cadr face) (caddr face)))
              (builder 'faces))
    (goto-char 0)
    (%mail-show-pictures! mail)))

(define (%mail-show-pictures! mail)
  ;; Shows the pictures that came with the shown message in its buffer:
  ;; each under the line of the HTML that has it, or else under the line
  ;; of its name. The program writes each out first, into the place where
  ;; fetched messages are kept.
  (when (and (option 'mail-inline-images) (frame-draws-images?)
             (json-ref mail 'account #f))
    (let ((drawn %mail-drawn))
      (define (place target)
        ;; Where the link with a target starts, or #f.
        (let ((link (find (lambda (link) (equal? (caddr link) target)) %mail-shown-links)))
          (and link (car link))))
      (let loop ((files (%mail-list (json-ref mail 'attachments))) (index 0))
        (when (pair? files)
          (let* ((file (car files))
                 (id (%mail-get file 'id))
                 (at (or (and id (place (string-append "cid:" id)))
                         (place (string-append "mail-file:" (number->string index))))))
            (when (and at (member (json-ref file 'kind "")
                                  '("image/png" "image/jpeg" "image/gif" "image/webp")))
              (%mail-request
               "attachment"
               (json-object 'account (json-ref mail 'account)
                            'mailbox (json-ref mail 'mailbox)
                            'uid (json-ref mail 'uid)
                            'index index)
               (lambda (result problem)
                 ;; Only into the text that it was fetched for.
                 (when (and (not problem) (= drawn %mail-drawn)
                            (member %mail-message-buffer (buffer-list)))
                   (with-current-buffer %mail-message-buffer
                     ;; A file that is no picture after all is left out.
                     (guard (e (#t #f))
                       (add-image! at (json-ref result 'file)
                                   (option 'inline-images-max-rows)))))))))
          (loop (cdr files) (+ index 1)))))))

(define-command (mail-toggle-html)
  "Show the message as HTML, laid out as text, or show its plain text."
  (let ((mail (or %mail-shown-message (error "No message is shown."))))
    (cond [(not (%mail-html mail)) (message "This message has no HTML.")]
          [(and %mail-shown-html (string-null? (json-ref mail 'text "")))
           (message "This message has no plain text.")]
          [else (%mail-draw-message! mail (not %mail-shown-html))])))

(define-links 'mail-message-mode #:links (lambda () %mail-shown-links))

;;; The files of a message

(define (%mail-file-at-point)
  ;; The place among the files of the shown message of the one whose name
  ;; point is on the line of, or #f.
  (let ((start (line-beginning-position))
        (end (line-end-position)))
    (let loop ((links %mail-shown-links))
      (cond [(null? links) #f]
            [(and (>= (car (car links)) start) (<= (cadr (car links)) end)
                  (string-prefix? "mail-file:" (caddr (car links))))
             (string->number (substring (caddr (car links)) 10
                                        (string-length (caddr (car links)))))]
            [else (loop (cdr links))]))))

(define (%mail-read-file prompt)
  ;; One of the files of the shown message, as its place among them: the
  ;; one of the line, the only one, or one that is asked for.
  (let* ((mail (or %mail-shown-message (error "No message is shown.")))
         (files (%mail-list (json-ref mail 'attachments)))
         (labels (let loop ((rest files) (index 1) (out '()))
                   (if (null? rest)
                       (reverse out)
                       ;; Two files can have one name: the number tells
                       ;; them apart.
                       (loop (cdr rest) (+ index 1)
                             (cons (string-append (number->string index) " "
                                                  (json-ref (car rest) 'name "?"))
                                   out))))))
    (cond [(null? files) (error "This message has no files.")]
          [(%mail-file-at-point)]
          [(null? (cdr files)) 0]
          [else
           (let ((chosen (string-trim (completing-read prompt labels 'mail-file))))
             (or (list-index (lambda (label) (equal? label chosen)) labels)
                 (error (string-append "There is no file " chosen "."))))])))

(define (%mail-fetch-file! index to replace use)
  ;; Has the program write a file of the shown message as a file here,
  ;; and calls `use` with its name: the name that is asked for, or one in
  ;; the place where fetched messages are kept.
  (let ((mail (or %mail-shown-message (error "No message is shown."))))
    (%mail-request
     "attachment"
     (apply json-object
            'account (json-ref mail 'account)
            'mailbox (json-ref mail 'mailbox)
            'uid (json-ref mail 'uid)
            'index index
            'replace replace
            (if to (list 'to to) '()))
     (lambda (result problem)
       (if problem (%mail-report problem) (use (json-ref result 'file)))))))

(define (%mail-open-file! index)
  ;; In the editor if it is text or a picture that the frame draws, and
  ;; else with the program that opens files of its kind.
  (%mail-fetch-file! index #f #t %dired-visit))

(define-command (mail-open-file)
  "Open a file that came with the message: the one of the line, or one
that is asked for. Text is shown here, and a picture where the frame draws
pictures; any other file is opened with the program of the
dired-open-program option."
  (%mail-open-file! (%mail-read-file "Open file: ")))

(define-command (mail-save-file)
  "Save a file that came with the message: the one of the line, or one
that is asked for. The name to save it under is asked for, and starts in
the directory of the mail-save-directory option."
  (let* ((index (%mail-read-file "Save file: "))
         (name (json-ref (list-ref (%mail-list (json-ref %mail-shown-message 'attachments)) index)
                         'name "unnamed"))
         (directory (let ((wanted (expand-file-name (option 'mail-save-directory))))
                      (if (file-directory? wanted) wanted (expand-file-name "~"))))
         (typed (expand-file-name
                 (read-file-name "Save the file as: " (string-append directory "/" name))))
         ;; A directory is where it goes, under its own name.
         (to (if (file-directory? typed) (string-append typed "/" name) typed)))
    (when (or (not (file-exists? to))
              (y-or-n? (string-append "There is a file " to " already. Write over it?")))
      (%mail-fetch-file! index to (file-exists? to)
                         (lambda (file) (message (string-append "Saved " file ".")))))))

;; The name of a file in a message is a link to it, and so is a picture
;; that the HTML of the message has from the message itself.
(define-link-type "mail-file"
  (lambda (rest)
    (%mail-open-file! (or (string->number rest) (error "There is no such file.")))))

(define-link-type "cid"
  (lambda (rest)
    (let* ((mail (or %mail-shown-message (error "No message is shown.")))
           (index (list-index (lambda (file) (equal? (%mail-get file 'id) rest))
                              (%mail-list (json-ref mail 'attachments)))))
      (if index
          (%mail-open-file! index)
          (error "The picture is not in the message.")))))

(define-command (mail-open-message)
  "Show the message of the line."
  (let* ((view (%mail-current-list))
         (row (%mail-row))
         (messages (%mail-shown-messages view)))
    (unless (< row (length messages)) (error "There is no message on this line."))
    (%mail-show-message! (buffer-name) (list-ref messages row))))

(define (%mail-step! step)
  ;; Shows the message so many places after the one that is shown, in the
  ;; list that it is of.
  (unless %mail-shown (error "No message is shown."))
  (let* ((name (car %mail-shown))
         (view (or (hash-table-ref %mail-lists name #f)
                   (error "The list of this message is not there any more.")))
         (messages (%mail-shown-messages view))
         (at (list-index (lambda (message) (equal? (%mail-key message) (cdr %mail-shown)))
                         messages))
         (next (and at (+ at step))))
    (if (and next (>= next 0) (< next (length messages)))
        (%mail-show-message! name (list-ref messages next))
        (message (if (> step 0) "This is the last message of the list."
                     "This is the first message of the list.")))))

(define-command (mail-next-message)
  "Show the message after this one in its list: the one before it in time."
  (%mail-step! 1))

(define-command (mail-previous-message)
  "Show the message before this one in its list: the one after it in time."
  (%mail-step! -1))

(define-command (mail-back-to-list)
  "Go to the list that the message is of, or to the list of mailboxes."
  (let ((buffers (buffer-list)))
    (cond [(and (equal? (buffer-name) %mail-message-buffer) %mail-shown
                (member (car %mail-shown) buffers))
           (switch-to-buffer (car %mail-shown))]
          [else (mail)])))

;;; Writing mail
;;;
;;; A message is written in a buffer as Emacs writes one: the lines of the
;;; header, a line that says where the text starts, and the text.
;;;
;;;   From: My Name <me@example.org>
;;;   To: Ada <ada@example.org>
;;;   Cc:
;;;   Bcc:
;;;   Subject: Tea
;;;   Attach: ~/report.pdf
;;;   --text follows this line--
;;;   Will you come?

(define %mail-separator "--text follows this line--")

(define-minor-mode mail-compose-mode "Mail-Compose"
  "Writing a message of mail: the header above the line that says where
the text starts, and the text under it. C-c C-c sends the message, C-c C-d
keeps it as a draft, C-c C-a asks for a file to send with it, and C-c C-k
gives it up. TAB in a line that names people chooses an address. Who it
is from says which account sends it. A file is a line Attach: with its
name in the header.")

;; What each buffer of a message that is being written is, by its name: a
;; list of the buffer to go back to, the address of the account, and the
;; further keys and values of the request, as what it answers.
(define %mail-composing (make-hash-table))

(define (%mail-account-of address)
  ;; The account of the option with an address, or #f.
  (let loop ((rest (option 'mail-accounts)))
    (cond [(null? rest) #f]
          [(equal? (string-downcase (%mail-address (car rest))) (string-downcase address))
           (car rest)]
          [else (loop (cdr rest))])))

(define (%mail-from account)
  ;; Who mail of an account is from, as a header has it.
  (let ((name (%mail-account-ref account 'name))
        (address (%mail-address account)))
    (if (string? name) (string-append name " <" address ">") address)))

(define (%mail-own-address? address)
  (and (%mail-account-of address) #t))

(define (%mail-bare-address text)
  ;; The address of one person as a header has them: what is between
  ;; < and >, or all of it.
  (let* ((open (let loop ((at (- (string-length text) 1)))
                 (cond [(< at 0) #f]
                       [(char=? (string-ref text at) #\<) at]
                       [else (loop (- at 1))])))
         (close (and open (string-search (substring text open (string-length text)) ">"))))
    (string-trim (if (and open close)
                     (substring text (+ open 1) (+ open close))
                     text))))

(define (%mail-current-account)
  ;; The address of the account that the buffer is about, or of the first
  ;; account.
  (cond
   [(%mail-account-at-point)]
   [(pair? (option 'mail-accounts)) (%mail-address (car (option 'mail-accounts)))]
   [else (error "Set the mail-accounts option to your mail accounts first.")]))

(define (%mail-signed text account)
  ;; The text of a message with the signature of the account at its end,
  ;; after the line that mail has for that: two dashes and a space.
  (let ((signature (%mail-account-ref account 'signature)))
    (if (and (string? signature) (not (string-null? (string-trim signature))))
        (string-append text "\n\n-- \n" (string-trim signature) "\n")
        text)))

(define (%mail-compose! address to cc subject text extra
                        #:key (files '()) (bcc "") (sign #t))
  ;; Opens a buffer to write a message in, with what is known of it, and
  ;; puts point where the writing goes on: after To if nobody is named,
  ;; else at the start of the text. The signature of the account is put
  ;; at the end, unless the text has it already, as that of a draft has.
  (let* ((account (or (%mail-account-of address)
                      (error (string-append "There is no mail account " address "."))))
         (back (buffer-name))
         (name (let free ((n 1))
                 (let ((name (string-append "*mail: new message"
                                            (if (= n 1) "" (string-append "<" (number->string n) ">"))
                                            "*")))
                   (if (member name (buffer-list)) (free (+ n 1)) name))))
         (header (string-append
                  "From: " (%mail-from account) "\n"
                  "To: " to "\n"
                  "Cc: " cc "\n"
                  "Bcc: " bcc "\n"
                  "Subject: " subject "\n"
                  (apply string-append
                         (map (lambda (file) (string-append "Attach: " file "\n")) files))
                  %mail-separator "\n")))
    (switch-to-buffer name)
    (insert header)
    (insert (if sign (%mail-signed text account) text))
    (enable-mode! 'mail-compose-mode)
    ;; What the buffer holds now is what was not written by the user: a
    ;; message that is no more than this is given up without a question.
    (hash-table-set! %mail-composing name (list back address extra (buffer-string)))
    (%mail-compose-colours!)
    (goto-char (if (string-null? to)
                   (+ (string-length (string-append "From: " (%mail-from account) "\n")) 4)
                   (string-length header)))
    (message "C-c C-c sends the message, C-c C-d keeps it as a draft, C-c C-k gives it up.")))

(define (%mail-compose-header-end)
  ;; Where the line that ends the header starts, or #f if it is gone.
  (let ((at (string-search (string-append "\n" (buffer-string))
                           (string-append "\n" %mail-separator "\n"))))
    at))

(define (%mail-compose-colours!)
  ;; Gives the header of the message of this buffer its colours: the name
  ;; of each line, and the line that ends it.
  (let ((end (%mail-compose-header-end)))
    (clear-faces!)
    (when end
      (let loop ((lines (string-split (buffer-substring 0 end) "\n")) (at 0))
        (when (pair? lines)
          (let* ((line (car lines))
                 (colon (string-search line ":")))
            (when (and colon (> (string-length line) 0)
                       (not (memv (string-ref line 0) '(#\space #\tab))))
              (add-face! at (+ at colon 1) 'mail-header))
            (loop (cdr lines) (+ at (string-length line) 1)))))
      (add-face! end (+ end (string-length %mail-separator)) 'mail-note))))

;; The colours follow what is typed.
(add-hook! 'post-command-hook
  (lambda ()
    (when (hash-table-contains? %mail-composing (buffer-name))
      (%mail-compose-colours!))))

(define-command (mail-compose-tab)
  "In a line of the header that names people, To, Cc or Bcc, choose one of
the people that the listed messages are from and to, and write the address
in the place of what is typed of it. In other lines, do what TAB does."
  (let* ((end (%mail-compose-header-end))
         (start (line-beginning-position))
         (before (buffer-substring start (point)))
         (colon (string-search before ":"))
         (field (and colon (string-downcase (string-trim (substring before 0 colon))))))
    (cond
     [(and end (< (point) end) (member field '("to" "cc" "bcc")))
      (let* ((people (sort (filter (lambda (person)
                                     ;; Not oneself.
                                     (not (%mail-own-address? (%mail-bare-address person))))
                                   (hash-table-values %mail-people-known))
                           string<?))
             ;; What is typed of the address: what follows the last comma
             ;; of the line, or its name.
             (from (let loop ((at (string-length before)))
                     (cond [(<= at (+ colon 1)) (+ colon 1)]
                           [(char=? (string-ref before (- at 1)) #\,) at]
                           [else (loop (- at 1))])))
             (typed (substring before from (string-length before))))
        (when (null? people)
          (error "No addresses are known yet: they come from the messages that are listed."))
        (let ((chosen (string-trim (completing-read "Address: " people 'mail-address))))
          (unless (string-null? chosen)
            (delete-region (+ start from) (point))
            (insert " " chosen))))]
     [else (call-command 'indent-for-tab-command)])))

(define (%mail-compose-parts)
  ;; What the buffer of a message holds: a list of the header, as pairs of
  ;; a name in small letters and a value, and the text.
  (let* ((whole (buffer-string))
         (mark (string-append "\n" %mail-separator "\n"))
         (at (string-search (string-append "\n" whole) mark)))
    (unless at
      (error (string-append "The line “" %mail-separator "” is gone: the header ends with it.")))
    (let ((header (substring whole 0 (max 0 (- at 1))))
          (text (substring whole (min (string-length whole) (+ at (string-length mark) -1))
                           (string-length whole))))
      (list
       (let loop ((lines (string-split header "\n")) (out '()))
         (cond
          [(null? lines) (reverse out)]
          [else
           (let* ((line (car lines))
                  (colon (string-search line ":")))
             (cond
              [(string-null? (string-trim line)) (loop (cdr lines) out)]
              ;; A line that goes on from the one before it.
              [(and (pair? out) (memv (string-ref line 0) '(#\space #\tab)))
               (loop (cdr lines)
                     (cons (cons (car (car out))
                                 (string-append (cdr (car out)) " " (string-trim line)))
                           (cdr out)))]
              [colon
               (loop (cdr lines)
                     (cons (cons (string-downcase (string-trim (substring line 0 colon)))
                                 (string-trim (substring line (+ colon 1) (string-length line))))
                           out))]
              [else (error (string-append "This line of the header has no name: " line))]))]))
       text))))

(define (%mail-header-values header name)
  ;; The values of all the lines of a header with a name.
  (map cdr (filter (lambda (line) (equal? (car line) name)) header)))

(define (%mail-header-line header name)
  ;; The values of a name as one line, with commas between.
  (let loop ((rest (filter (lambda (value) (not (string-null? value)))
                           (%mail-header-values header name)))
             (out ""))
    (cond [(null? rest) out]
          [else (loop (cdr rest)
                      (string-append out (if (string-null? out) "" ", ") (car rest)))])))

(define (%mail-compose-request)
  ;; The parameters of a request for the message of this buffer, and what
  ;; the buffer is for.
  (let* ((pending (or (hash-table-ref %mail-composing (buffer-name) #f)
                      (error "This buffer is not a message of mail.")))
         (parts (%mail-compose-parts))
         (header (car parts))
         (from (%mail-header-line header "from"))
         ;; The account that sends is the one that the message is from, if
         ;; it is from one; else the one that the buffer was made for.
         (address (let ((account (%mail-account-of (%mail-bare-address from))))
                    (if account (%mail-address account) (cadr pending)))))
    (when (string-null? from) (error "The message is from nobody: write an address after From."))
    (cons pending
          (append
           (json-object 'account address
                        'from from
                        'to (%mail-header-line header "to")
                        'cc (%mail-header-line header "cc")
                        'bcc (%mail-header-line header "bcc")
                        'subject (%mail-header-line header "subject")
                        'text (cadr parts)
                        'attachments (list->vector
                                      (map expand-file-name
                                           (filter (lambda (file) (not (string-null? file)))
                                                   (%mail-header-values header "attach")))))
           (caddr pending)))))

(define (%mail-compose-leave! name)
  ;; Closes the buffer of a message and goes back to where it came from.
  (let ((pending (hash-table-ref %mail-composing name #f)))
    (hash-table-delete! %mail-composing name)
    (when (member name (buffer-list)) (kill-buffer name))
    (when (and pending (member (car pending) (buffer-list)))
      (switch-to-buffer (car pending)))))

(define (%mail-drop-draft! params)
  ;; Moves the draft that a message was written from to the trash: it was
  ;; sent, or kept again as a new draft.
  (let ((draft (%mail-get params 'draft_of)))
    (when draft
      (guard (e (#t #f))
        (let* ((address (or (%mail-get draft 'account) (json-ref params 'account)))
               (trash (%mail-mailbox-of-role address "trash"))
               (uids (list (json-ref draft 'uid))))
          (%mail-request "move"
                         (json-object 'account address
                                      'mailbox (json-ref draft 'mailbox)
                                      'uids (list->vector uids)
                                      'to (json-ref trash 'id))
                         (lambda (result problem)
                           (if problem
                               (%mail-report problem)
                               (%mail-drop-from-lists! address (json-ref draft 'mailbox)
                                                       uids)))))))))

;; The messages that the program was given and has not answered for, by
;; the names of their buffers: one is not given twice.
(define %mail-busy (make-hash-table))

(define (%mail-compose-give! method done)
  ;; Gives the message of this buffer to the program, to send or to keep.
  ;; `done` is called with the parameters and the result when that went
  ;; well, and then the buffer is closed; else it stays, to try again.
  (let* ((name (buffer-name))
         (request (%mail-compose-request))
         (pending (car request))
         (params (cdr request)))
    (when (eq? (hash-table-ref %mail-busy name #f) pending)
      (error "The mail program has this message already. Wait for its answer."))
    (when (and (equal? method "send")
               (string-null? (string-trim (string-append (json-ref params 'to)
                                                         (json-ref params 'cc)
                                                         (json-ref params 'bcc)))))
      (error "The message is to nobody: write an address after To."))
    (%mail-request
     method params
     (lambda (result problem)
       (when (eq? (hash-table-ref %mail-busy name #f) pending)
         (hash-table-delete! %mail-busy name))
       (cond
        [problem (%mail-report problem)]
        [else
         (%mail-drop-draft! params)
         ;; Only the buffer that it was given from is closed: another
         ;; can have its name by now.
         (when (eq? (hash-table-ref %mail-composing name #f) pending)
           (%mail-compose-leave! name))
         (done params result)])))
    (hash-table-set! %mail-busy name pending)))

(define-command (mail-compose-send)
  "Send the message that this buffer holds."
  (%mail-compose-give!
   "send"
   (lambda (params result)
     ;; What it answers is answered now, in the lists that show it.
     (let ((answered (%mail-get params 'answers)))
       (when answered
         (%mail-set-in-lists! (json-ref params 'account) (json-ref answered 'mailbox)
                              (list (json-ref answered 'uid)) 'answered #t)))
     (%mail-load-sent! (json-ref params 'account))
     (let ((note (%mail-get result 'note)))
       (message (if note (string-append "Mail: " note) "The message is sent.")))))
  (message "Sending…"))

(define-command (mail-compose-draft)
  "Keep the message that this buffer holds as a draft, in the mailbox for
drafts of its account, and close the buffer. E in that mailbox goes on
with it. A draft that the message was written from goes to the trash."
  (%mail-compose-give!
   "draft"
   (lambda (params result) (message "The message is kept as a draft."))))

(define-command (mail-compose-cancel)
  "Give up the message that this buffer holds. If something was written
in it, that is asked about first."
  (let ((pending (or (hash-table-ref %mail-composing (buffer-name) #f)
                     (error "This buffer is not a message of mail."))))
    (when (or (equal? (buffer-string) (cadddr pending))
              (y-or-n? "Give up what you wrote in this message?"))
      (%mail-compose-leave! (buffer-name))
      (message "The message was not sent."))))

(define-command (mail-compose-attach)
  "Ask for a file to send with the message, and name it in the header."
  (unless (hash-table-contains? %mail-composing (buffer-name))
    (error "This buffer is not a message of mail."))
  (let* ((file (read-file-name "File to send: "))
         (whole (buffer-string))
         (at (string-search (string-append "\n" whole) (string-append "\n" %mail-separator "\n"))))
    (unless at (error (string-append "The line “" %mail-separator "” is gone.")))
    (unless (file-exists? file) (error (string-append "There is no file " file ".")))
    (let ((here (point))
          (line (string-append "Attach: " file "\n")))
      (goto-char at)
      (insert line)
      ;; Point stays in what it was in.
      (goto-char (if (>= here at) (+ here (string-length line)) here)))))

(define-command (mail-compose)
  "Write a new message, from the account of this buffer."
  (unless %mail-process (%mail-start!))
  (%mail-compose! (%mail-current-account) "" "" "" "" (json-object)))

(define (%mail-with-message use)
  ;; Calls `use` with the buffer of the list, the list and the whole
  ;; message that a command is for: the shown one, or the one of the line,
  ;; which is fetched. The message says where it is from.
  (let* ((selected (%mail-selected))
         (name (car selected))
         (view (hash-table-ref %mail-lists name #f)))
    (when (null? (cdr selected)) (error "There is no message on this line."))
    (let* ((message (car (cdr selected)))
           (address (json-ref message 'account #f))
           (id (json-ref message 'mailbox #f)))
      (if (and (equal? (buffer-name) %mail-message-buffer) %mail-shown-message
               (equal? (%mail-key %mail-shown-message) (%mail-key message)))
          (use name view %mail-shown-message)
          (%mail-request
           "message"
           (json-object 'account address 'mailbox id 'uid (json-ref message 'uid))
           (lambda (result problem)
             (if problem
                 (%mail-report problem)
                 (use name view (%mail-tagged result address id #f)))))))))

(define (%mail-prefixed prefix subject)
  ;; The subject with a mark before it, once.
  (let ((subject (string-trim subject)))
    (if (and (>= (string-length subject) (string-length prefix))
             (string-ci=? (substring subject 0 (string-length prefix)) prefix))
        subject
        (string-append prefix " " subject))))

(define (%mail-quoted mail)
  ;; The text of a message as an answer has it: who wrote it and when,
  ;; and each line after a mark.
  (string-append
   "\n\nOn " (string-trim (%mail-date (json-ref mail 'date 0))) ", "
   (%mail-people (json-ref mail 'from)) " wrote:\n"
   (apply string-append
          (map (lambda (line) (string-append (if (string-null? line) ">" "> ") line "\n"))
               (string-split (%mail-text mail) "\n")))))

(define (%mail-answer-keys view mail)
  ;; What a request says of the message that is answered.
  (let ((id (%mail-get mail 'message_id)))
    (append
     (json-object 'answers (json-object 'mailbox (json-ref mail 'mailbox)
                                        'uid (json-ref mail 'uid)))
     (if id
         (json-object 'in_reply_to id
                      'references (list->vector
                                   (append (filter (lambda (other) (not (equal? other id)))
                                                   (%mail-list (json-ref mail 'references)))
                                           (list id))))
         '()))))

(define (%mail-reply! all?)
  (%mail-with-message
   (lambda (name view mail)
     (let* ((address (json-ref mail 'account))
            ;; Who an answer goes to: who the message says, or who it is from.
            (target (let ((asked (%mail-list (json-ref mail 'reply_to))))
                      (if (pair? asked) asked (%mail-list (json-ref mail 'from)))))
            (targets (map (lambda (person) (json-ref person 'address "")) target))
            ;; The others that it went to, without oneself and those above.
            (others (filter (lambda (person)
                              (let ((other (json-ref person 'address "")))
                                (not (or (%mail-own-address? other) (member other targets)))))
                            (append (%mail-list (json-ref mail 'to))
                                    (%mail-list (json-ref mail 'cc))))))
       (%mail-compose! address
                       (%mail-addresses (list->vector target))
                       (if all? (%mail-addresses (list->vector others)) "")
                       (%mail-prefixed "Re:" (json-ref mail 'subject ""))
                       (%mail-quoted mail)
                       (%mail-answer-keys view mail))))))

(define-command (mail-reply)
  "Answer the message: write to who it is from."
  (%mail-reply! #f))

(define-command (mail-reply-all)
  "Answer the message to all: write to who it is from, with a copy to the
others that it went to."
  (%mail-reply! #t))

(define-command (mail-forward)
  "Send the message on to someone: write a message with its text in it. If
it has files, the message itself goes with the new one as a file, so that
they are not lost."
  (%mail-with-message
   (lambda (name view mail)
     (let ((file (%mail-get mail 'file)))
       (%mail-compose!
        (json-ref mail 'account) "" ""
        (%mail-prefixed "Fwd:" (json-ref mail 'subject ""))
        (string-append
         "\n\n---------- Forwarded message ----------\n"
         "From: " (%mail-addresses (json-ref mail 'from)) "\n"
         "Date: " (string-trim (%mail-date (json-ref mail 'date 0))) "\n"
         "Subject: " (json-ref mail 'subject "") "\n"
         "To: " (%mail-addresses (json-ref mail 'to)) "\n\n"
         (%mail-text mail) "\n")
        (json-object)
        #:files (if (and file (pair? (%mail-list (json-ref mail 'attachments))))
                    (list file)
                    '()))))))

(define (%mail-fetch-files! mail use)
  ;; Has the program write all the files of a message out, into the place
  ;; where fetched messages are kept, and calls `use` with their names. A
  ;; file that cannot be written is left out, and said.
  (let ((count (length (%mail-list (json-ref mail 'attachments)))))
    (let loop ((index 0) (files '()))
      (if (>= index count)
          (use (reverse files))
          (%mail-request
           "attachment"
           (json-object 'account (json-ref mail 'account)
                        'mailbox (json-ref mail 'mailbox)
                        'uid (json-ref mail 'uid)
                        'index index)
           (lambda (result problem)
             (%mail-report problem)
             (loop (+ index 1)
                   (if problem files (cons (json-ref result 'file) files)))))))))

(define-command (mail-edit-draft)
  "Go on with the draft of the line: write it in a buffer again. When it
is sent, the draft goes to the trash."
  ;; Asked before the message is fetched, so that the answer is at once.
  (let* ((selected (%mail-selected))
         (view (hash-table-ref %mail-lists (car selected) #f)))
    (unless (and (pair? (cdr selected))
                 (or (eq? (json-ref (car (cdr selected)) 'draft) #t)
                     (equal? (%mail-get (mail-list-mailbox view) 'role) "drafts")))
      (error "This message is not a draft.")))
  (%mail-with-message
   (lambda (name view mail)
     ;; Its files are written out first, to go with it again.
     (%mail-fetch-files!
      mail
      (lambda (files)
        (%mail-compose! (json-ref mail 'account)
                        (%mail-addresses (json-ref mail 'to))
                        (%mail-addresses (json-ref mail 'cc))
                        (json-ref mail 'subject "")
                        (%mail-text mail)
                        ;; What the draft answers stays what it answers.
                        (let ((talk (%mail-list (json-ref mail 'references))))
                          (append
                           (json-object 'draft_of
                                        (json-object 'account (json-ref mail 'account)
                                                     'mailbox (json-ref mail 'mailbox)
                                                     'uid (json-ref mail 'uid)))
                           (if (pair? talk)
                               (json-object 'in_reply_to (car (reverse talk))
                                            'references (list->vector talk))
                               '())
                           ;; And the message that it answers is marked
                           ;; when this one is sent.
                           (let ((answered (%mail-get mail 'answers)))
                             (if answered (json-object 'answers answered) '()))))
                        #:files files
                        #:bcc (%mail-addresses (json-ref mail 'bcc))
                        ;; The draft has the signature in its text.
                        #:sign #f))))))

(define-key 'mail-compose-mode "C-c C-c" 'mail-compose-send)
(define-key 'mail-compose-mode "C-c C-d" 'mail-compose-draft)
(define-key 'mail-compose-mode "C-c C-a" 'mail-compose-attach)
(define-key 'mail-compose-mode "C-c C-k" 'mail-compose-cancel)
(define-key 'mail-compose-mode "TAB" 'mail-compose-tab)

;; The keys are those of mu4e where it has one for the thing, and u for
;; not read, where mu4e has the key that is help here. n, p and q are as
;; in the other lists of the editor.
(for-each
 (lambda (binding) (define-key 'mail-mode (car binding) (cadr binding)))
 '(("RET" mail-open-mailbox) ("g" mail-refresh) ("j" mail-jump) ("s" mail-search)
   ("/" mail-search-all)
   ("C" mail-compose)
   ("n" next-line) ("p" previous-line) ("q" previous-buffer)))

(for-each
 (lambda (binding) (define-key 'mail-list-mode (car binding) (cadr binding)))
 '(("RET" mail-open-message) ("g" mail-list-refresh) (">" mail-list-more)
   ("j" mail-jump) ("s" mail-search) ("/" mail-search-all) ("P" mail-toggle-threads)
   ("n" next-line) ("p" previous-line) ("q" mail)
   ("!" mail-mark-read) ("u" mail-mark-unread) ("+" mail-star) ("-" mail-unstar)
   ("r" mail-archive) ("d" mail-trash) ("S" mail-junk) ("m" mail-move)
   ("C" mail-compose) ("R" mail-reply) ("W" mail-reply-all) ("F" mail-forward)
   ("E" mail-edit-draft)))

(for-each
 (lambda (binding) (define-key 'mail-message-mode (car binding) (cadr binding)))
 '(("n" mail-next-message) ("p" mail-previous-message) ("q" mail-back-to-list)
   ("j" mail-jump) ("s" mail-search) ("/" mail-search-all)
   ("SPC" scroll-up-command) ("DEL" scroll-down-command)
   ("h" mail-toggle-html) ("o" mail-open-file) ("e" mail-save-file)
   ("u" mail-mark-unread) ("+" mail-star) ("-" mail-unstar)
   ("r" mail-archive) ("d" mail-trash) ("S" mail-junk) ("m" mail-move)
   ("C" mail-compose) ("R" mail-reply) ("W" mail-reply-all) ("F" mail-forward)))

;; RET for the link or the file at point, TAB and S-TAB from one to the
;; next: as in every buffer that is only read.
(define-link-keys 'mail-message-mode)

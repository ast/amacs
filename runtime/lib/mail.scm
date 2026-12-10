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
;;; region. The program waits for new mail and tells of it.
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
server that does that itself, give (save-sent #f). user is the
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

(define-option 'mail-page 50
  "How many messages of a mailbox are listed at first, and how many more >
adds.")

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
;; Why the program is not running, if it stopped by itself.
(define %mail-note #f)
(define %mail-redraw-due #f)

(define %mail-buffer "*mail*")
(define %mail-message-buffer "*mail message*")
;; The buffer of the list that the shown message is of, and its uid.
(define %mail-shown #f)
;; The shown message, as the program gave it.
(define %mail-shown-message #f)

;; A list of messages: of which mailbox, the messages, the newest first,
;; how many the mailbox has, and whether there are earlier ones.
(define-record-type <mail-list>
  (%make-mail-list account mailbox messages total more loading)
  mail-list?
  (account mail-list-account)
  (mailbox mail-list-mailbox)
  (messages mail-list-messages %mail-list-set-messages!)
  (total mail-list-total %mail-list-set-total!)
  (more mail-list-more? %mail-list-set-more!)
  (loading mail-list-loading? %mail-list-set-loading!))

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
    (set! %mail-pending (make-hash-table))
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
    (when (pair? messages)
      (let* ((newest (car messages))
             (who (%mail-people (json-ref newest 'from)))
             (what (if (= count 1)
                       (json-ref newest 'subject "")
                       (string-append (number->string count) " new messages"))))
        (message (string-append "Mail from " who ": " what))
        (when (option 'mail-notify)
          (let ((program (option 'mail-notify-program)))
            ;; A desktop without the program is no reason to stop.
            (guard (e (#t #f))
              (start-process (car program)
                             (append (cdr program)
                                     (list (string-append "Mail from " who) what)))))))
      (for-each
       (lambda (name)
         (let ((view (hash-table-ref %mail-lists name #f)))
           (when (and view
                      (equal? (mail-list-account view) account)
                      (equal? (json-ref (mail-list-mailbox view) 'id) mailbox))
             ;; The new ones before those that are there, each once.
             (let ((known (map (lambda (message) (json-ref message 'uid))
                               (mail-list-messages view))))
               (%mail-list-set-messages!
                view
                (append (filter (lambda (message)
                                  (not (member (json-ref message 'uid) known)))
                                messages)
                        (mail-list-messages view)))
               (%mail-list-set-total! view (+ (mail-list-total view) count))))))
       (hash-table-keys %mail-lists))
      (%mail-changed!))))

(define (%mail-start!)
  (let ((accounts (option 'mail-accounts)))
    (unless (pair? accounts)
      (error "Set the mail-accounts option to your mail accounts first."))
    ;; The passwords are asked for before the program is started.
    (let ((params (map %mail-account-params accounts)))
      (set! %mail-input "")
      (set! %mail-next-id 0)
      (set! %mail-pending (make-hash-table))
      (set! %mail-states (make-hash-table))
      (set! %mail-mailboxes (make-hash-table))
      (set! %mail-note #f)
      (set! %mail-process
            (make-process "mail" (option 'mail-program)
                          #:filter %mail-filter
                          #:stderr %mail-stderr
                          #:sentinel %mail-sentinel
                          #:directory 'local))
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

(define (%mail-redraw!)
  (let ((buffers (buffer-list)))
    (when (member %mail-buffer buffers)
      (%mail-draw-mailboxes!))
    (for-each
     (lambda (name)
       (if (member name buffers)
           (%mail-draw-list! name)
           ;; A buffer that was killed shows nothing any more.
           (hash-table-delete! %mail-lists name)))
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

(define (%mail-person person)
  (or (%mail-get person 'name) (json-ref person 'address "?")))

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
                  (name (%mail-get person 'name))
                  (address (json-ref person 'address "?")))
             (loop (cdr rest)
                   (string-append out (if (string-null? out) "" ", ")
                                  (if name
                                      (string-append name " <" address ">")
                                      address))))])))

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

(define (%mail-draw-list! name)
  (let* ((view (hash-table-ref %mail-lists name #f))
         (builder (%mail-builder))
         ;; A message is one line: what it is about gets the columns
         ;; that the window has left.
         (room (max 20 (- (window-width) 1 2 1 16 2 20 2))))
    (when view
      (for-each
       (lambda (message)
         (let ((face (and (eq? (json-ref message 'seen) #f) 'mail-unread)))
           (builder 'emit (%mail-flags message) 'mail-flag)
           (builder 'emit " " #f)
           (builder 'emit (%mail-date (json-ref message 'date 0)) 'mail-date)
           (builder 'emit "  " #f)
           (builder 'emit (%mail-clip (%mail-people (json-ref message 'from)) 20)
                    (or face 'mail-sender))
           (builder 'emit "  " #f)
           (builder 'emit (let ((subject (json-ref message 'subject "")))
                            (if (string-null? subject) "(no subject)" (%mail-cut subject room)))
                    face)
           (builder 'emit "\n" #f)))
       (mail-list-messages view))
      (builder 'emit
               (cond [(mail-list-loading? view) "Getting the messages…"]
                     [(null? (mail-list-messages view)) "There are no messages here."]
                     [(mail-list-more? view)
                      (string-append "There are earlier messages: > shows more. "
                                     (number->string (length (mail-list-messages view)))
                                     " of " (number->string (mail-list-total view)) ".")]
                     [else ""])
               'mail-note)
      (with-current-buffer name
        (%mail-fill-buffer! builder)))))

;;; Commands

(define-major-mode mail-mode special-mode "Mail"
  "Major mode of the list of mailboxes of your mail accounts. Before each
mailbox is the number of its messages that are not read. RET shows the
messages of the mailbox of the line, j those of a mailbox that is asked
for, and g asks the servers for the mailboxes again.")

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
that is asked for.")

(define-major-mode mail-message-mode special-mode "Mail-Message"
  "Major mode of one message of mail: who it is from and to, and what it
says. R answers it, W answers all that it went to, F sends it on and C
writes a new message. n and p show the message after and before it in the
list, and q goes back to the list. u marks the message as not read, + puts a star on it and
- takes it off, and r, d, S and m move it to the archive, the trash, the
spam or a mailbox that is asked for, and show the next one.")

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

(define (%mail-list-buffer address mailbox)
  (string-append "*mail: " address " / " (%mail-mailbox-name mailbox) "*"))

(define (%mail-load! name before)
  ;; Asks for messages of the list of a buffer: the newest, or those
  ;; before a uid, which are added after the ones that are there.
  (let ((view (hash-table-ref %mail-lists name #f)))
    (when (and view (not (mail-list-loading? view)))
      (%mail-list-set-loading! view #t)
      (%mail-request
       "messages"
       (apply json-object
              'account (mail-list-account view)
              'mailbox (json-ref (mail-list-mailbox view) 'id)
              'count (option 'mail-page)
              (if before (list 'before before) '()))
       (lambda (result problem)
         (%mail-list-set-loading! view #f)
         (if problem
             (%mail-report problem)
             (let ((messages (%mail-list (json-ref result 'messages))))
               (%mail-list-set-messages!
                view (if before (append (mail-list-messages view) messages) messages))
               (%mail-list-set-total! view (json-ref result 'total 0))
               (%mail-list-set-more! view (eq? (json-ref result 'more) #t))))
         (%mail-changed!)))
      (%mail-changed!))))

(define-command (mail-open-mailbox)
  "Show the messages of the mailbox of the line."
  (let ((row (%mail-row)))
    (let ((what (and (< row (length %mail-rows)) (list-ref %mail-rows row))))
      (unless what (error "There is no mailbox on this line."))
      (%mail-open-list! (car what) (cdr what)))))

(define (%mail-open-list! address mailbox)
  ;; Shows the messages of a mailbox of an account, in its buffer.
  (let ((name (%mail-list-buffer address mailbox)))
    (unless (hash-table-contains? %mail-lists name)
      (hash-table-set! %mail-lists name
                       (%make-mail-list address mailbox '() 0 #f #f)))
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
  (let* ((view (%mail-current-list))
         (messages (mail-list-messages view)))
    (cond [(not (mail-list-more? view)) (message "There are no earlier messages.")]
          [(pair? messages)
           (%mail-load! (buffer-name) (json-ref (car (reverse messages)) 'uid))])))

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
           (found (filter (lambda (message) (equal? (json-ref message 'uid) (cdr %mail-shown)))
                          (mail-list-messages view))))
      (cons (car %mail-shown) found))]
   [else
    (let* ((view (%mail-current-list))
           (messages (mail-list-messages view))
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

(define (%mail-flag! key value)
  ;; Says of the selected messages that they are read or starred, or not,
  ;; on the server, and then in the list.
  (let* ((selected (%mail-selected))
         (name (car selected))
         (view (hash-table-ref %mail-lists name #f))
         (uids (%mail-uids (cdr selected)))
         (flagged? (eq? key 'flagged)))
    (when (null? uids) (error "There is no message on this line."))
    (%mail-request
     "flag"
     (json-object 'account (mail-list-account view)
                  'mailbox (json-ref (mail-list-mailbox view) 'id)
                  'uids (list->vector uids)
                  (if flagged? 'flagged 'seen) value)
     (lambda (result problem)
       (if problem
           (%mail-report problem)
           (begin
             (%mail-list-set-messages!
              view
              (map (lambda (message)
                     (if (member (json-ref message 'uid) uids)
                         (%mail-with message key value)
                         message))
                   (mail-list-messages view)))
             (%mail-changed!)))))
    ;; On to the next line, as after reading one.
    (when (and (hash-table-contains? %mail-lists (buffer-name)) (= (length uids) 1))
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
         (uids (%mail-uids (cdr selected)))
         (in-message? (equal? (buffer-name) %mail-message-buffer)))
    (when (null? uids) (error "There is no message on this line."))
    (let* ((to (target (mail-list-account view)))
           ;; The one to show when the shown one is gone: the next of the
           ;; list, or the one before it.
           (after (and in-message?
                       (let loop ((rest (%mail-uids (mail-list-messages view))) (before #f))
                         (cond [(null? rest) before]
                               [(equal? (car rest) (car uids))
                                (if (pair? (cdr rest)) (cadr rest) before)]
                               [else (loop (cdr rest) (car rest))])))))
      (%mail-request
       "move"
       (json-object 'account (mail-list-account view)
                    'mailbox (json-ref (mail-list-mailbox view) 'id)
                    'uids (list->vector uids)
                    'to (json-ref to 'id))
       (lambda (result problem)
         (if problem
             (%mail-report problem)
             (begin
               (%mail-list-set-messages!
                view
                (filter (lambda (message) (not (member (json-ref message 'uid) uids)))
                        (mail-list-messages view)))
               (%mail-list-set-total! view (max 0 (- (mail-list-total view) (length uids))))
               (message (string-append
                         (if (= (length uids) 1)
                             "Moved the message to "
                             (string-append "Moved " (number->string (length uids))
                                            " messages to "))
                         (%mail-mailbox-name to) "."))
               (when (and in-message? (equal? (buffer-name) %mail-message-buffer))
                 (if after
                     (%mail-show-message! name after)
                     (mail-back-to-list)))
               (%mail-changed!))))))))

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
         (label (lambda (mailbox)
                  (apply string-append
                         (append (map (lambda (part) (string-append part "/"))
                                      (%mail-list (json-ref mailbox 'path)))
                                 (list (%mail-mailbox-name mailbox))))))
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

(define-command (mail-jump)
  "Show the messages of a mailbox that is asked for: one of the account
of this list or of this message, or in the list of mailboxes of the
account that the line is under."
  (let ((address
         (cond
          [(hash-table-ref %mail-lists (buffer-name) #f) => mail-list-account]
          [(and (equal? (buffer-name) %mail-message-buffer) %mail-shown
                (hash-table-ref %mail-lists (car %mail-shown) #f))
           => mail-list-account]
          [else
           ;; The account of the nearest mailbox at or before the line, or
           ;; else the first account.
           (let* ((row (%mail-row))
                  (before (reverse (if (< row (length %mail-rows))
                                       (list-tail (reverse %mail-rows)
                                                  (- (length %mail-rows) row 1))
                                       %mail-rows)))
                  (found (filter pair? before)))
             (cond [(pair? found) (car (car found))]
                   [(pair? (option 'mail-accounts)) (%mail-address (car (option 'mail-accounts)))]
                   [else (error "There are no mail accounts.")]))])))
    (%mail-open-list! address (%mail-read-mailbox "Go to mailbox: " address))))

(define (%mail-show-message! name uid)
  ;; Shows the message with a uid of the list of a buffer.
  (let ((view (or (hash-table-ref %mail-lists name #f)
                  (error "The list of this message is not there any more."))))
    (%mail-request
     "message"
     (json-object 'account (mail-list-account view)
                  'mailbox (json-ref (mail-list-mailbox view) 'id)
                  'uid uid)
     (lambda (result problem)
       (if problem
           (%mail-report problem)
           (begin
             (set! %mail-shown (cons name uid))
             (%mail-draw-message! result)
             ;; It is read now, here and on the server.
             (when (and (option 'mail-mark-read) (eq? (json-ref result 'seen) #f))
               (%mail-request
                "flag"
                (json-object 'account (mail-list-account view)
                             'mailbox (json-ref (mail-list-mailbox view) 'id)
                             'uids (vector uid)
                             'seen #t)
                (lambda (result problem)
                  (if problem
                      (%mail-report problem)
                      (begin
                        (%mail-list-set-messages!
                         view
                         (map (lambda (message)
                                (if (equal? (json-ref message 'uid) uid)
                                    (%mail-with message 'seen #t)
                                    message))
                              (mail-list-messages view)))
                        (%mail-changed!))))))))))))

(define (%mail-draw-message! mail)
  (set! %mail-shown-message mail)
  (let ((builder (%mail-builder)))
    (define (header! name value)
      (unless (string-null? value)
        (builder 'emit (string-append name ": ") 'mail-header)
        (builder 'emit (string-append value "\n") #f)))
    (header! "From" (%mail-addresses (json-ref mail 'from)))
    (header! "To" (%mail-addresses (json-ref mail 'to)))
    (header! "Cc" (%mail-addresses (json-ref mail 'cc)))
    (header! "Date" (string-trim (%mail-date (json-ref mail 'date 0))))
    (header! "Subject" (json-ref mail 'subject ""))
    (for-each
     (lambda (file)
       (builder 'emit "File: " 'mail-header)
       (builder 'emit (string-append (json-ref file 'name "?") "  ") #f)
       (builder 'emit (string-append "(" (json-ref file 'kind "") ", "
                                     (number->string (json-ref file 'size 0)) " bytes)\n")
                'mail-note))
     (%mail-list (json-ref mail 'attachments)))
    (builder 'emit "\n" #f)
    (let ((text (json-ref mail 'text "")))
      (builder 'emit (if (string-null? text) "(The message has no text.)" text)
               (and (string-null? text) 'mail-note)))
    (builder 'emit "\n" #f)
    (switch-to-buffer %mail-message-buffer)
    (unless (eq? (major-mode) 'mail-message-mode) (mail-message-mode))
    (%replace-buffer-text! (builder 'text))
    (for-each (lambda (face) (add-face! (car face) (cadr face) (caddr face)))
              (builder 'faces))
    (goto-char 0)))

(define-command (mail-open-message)
  "Show the message of the line."
  (let* ((view (%mail-current-list))
         (row (%mail-row))
         (messages (mail-list-messages view)))
    (unless (< row (length messages)) (error "There is no message on this line."))
    (%mail-show-message! (buffer-name) (json-ref (list-ref messages row) 'uid))))

(define (%mail-step! step)
  ;; Shows the message so many places after the one that is shown, in the
  ;; list that it is of.
  (unless %mail-shown (error "No message is shown."))
  (let* ((name (car %mail-shown))
         (view (or (hash-table-ref %mail-lists name #f)
                   (error "The list of this message is not there any more.")))
         (uids (map (lambda (message) (json-ref message 'uid)) (mail-list-messages view)))
         (at (let loop ((rest uids) (place 0))
               (cond [(null? rest) #f]
                     [(equal? (car rest) (cdr %mail-shown)) place]
                     [else (loop (cdr rest) (+ place 1))])))
         (next (and at (+ at step))))
    (if (and next (>= next 0) (< next (length uids)))
        (%mail-show-message! name (list-ref uids next))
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
gives it up. Who it is from says which account sends it. A file is a line
Attach: with its name in the header.")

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

(define (%mail-current-account)
  ;; The address of the account that the buffer is about, or of the first
  ;; account.
  (cond
   [(hash-table-ref %mail-lists (buffer-name) #f) => mail-list-account]
   [(and (equal? (buffer-name) %mail-message-buffer) %mail-shown
         (hash-table-ref %mail-lists (car %mail-shown) #f))
    => mail-list-account]
   [(pair? (option 'mail-accounts)) (%mail-address (car (option 'mail-accounts)))]
   [else (error "Set the mail-accounts option to your mail accounts first.")]))

(define (%mail-compose! address to cc subject text extra #:optional (files '()))
  ;; Opens a buffer to write a message in, with what is known of it, and
  ;; puts point where the writing goes on: after To if nobody is named,
  ;; else at the start of the text.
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
                  "Bcc: \n"
                  "Subject: " subject "\n"
                  (apply string-append
                         (map (lambda (file) (string-append "Attach: " file "\n")) files))
                  %mail-separator "\n")))
    (switch-to-buffer name)
    (insert header)
    (insert text)
    (enable-mode! 'mail-compose-mode)
    (hash-table-set! %mail-composing name (list back address extra))
    (goto-char (if (string-null? to)
                   (+ (string-length (string-append "From: " (%mail-from account) "\n")) 4)
                   (string-length header)))
    (message "C-c C-c sends the message, C-c C-d keeps it as a draft, C-c C-k gives it up.")))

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
         (address (let loop ((rest (option 'mail-accounts)))
                    (cond [(null? rest) (cadr pending)]
                          [(string-search (string-downcase from)
                                          (string-downcase (%mail-address (car rest))))
                           (%mail-address (car rest))]
                          [else (loop (cdr rest))]))))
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

(define-command (mail-compose-send)
  "Send the message that this buffer holds."
  (let* ((name (buffer-name))
         (request (%mail-compose-request))
         (params (cdr request)))
    (when (string-null? (string-trim (string-append (json-ref params 'to) (json-ref params 'cc)
                                                    (json-ref params 'bcc))))
      (error "The message is to nobody: write an address after To."))
    (message "Sending…")
    (%mail-request
     "send" params
     (lambda (result problem)
       (cond
        ;; The buffer stays, to try again.
        [problem (%mail-report problem)]
        [else
         (let ((note (%mail-get result 'note))
               (draft (%mail-get params 'draft_of)))
           ;; A draft that was sent is a draft no more.
           (when draft
             (guard (e (#t #f))
               (let ((trash (%mail-mailbox-of-role (json-ref params 'account) "trash")))
                 (%mail-request "move"
                                (json-object 'account (json-ref params 'account)
                                             'mailbox (json-ref draft 'mailbox)
                                             'uids (vector (json-ref draft 'uid))
                                             'to (json-ref trash 'id))
                                %mail-reporting))))
           ;; What it answers is answered now, in the lists that show it.
           (let ((answered (%mail-get params 'answers)))
             (when answered
               (hash-table-walk
                %mail-lists
                (lambda (list-name view)
                  (when (and (equal? (mail-list-account view) (json-ref params 'account))
                             (equal? (json-ref (mail-list-mailbox view) 'id)
                                     (json-ref answered 'mailbox)))
                    (%mail-list-set-messages!
                     view
                     (map (lambda (message)
                            (if (equal? (json-ref message 'uid) (json-ref answered 'uid))
                                (%mail-with message 'answered #t)
                                message))
                          (mail-list-messages view))))))
               (%mail-changed!)))
           (%mail-compose-leave! name)
           (message (if note (string-append "Mail: " note) "The message is sent.")))])))))

(define-command (mail-compose-draft)
  "Keep the message that this buffer holds as a draft, in the mailbox for
drafts of its account, and close the buffer. E in that mailbox goes on
with it."
  (let* ((name (buffer-name))
         (request (%mail-compose-request)))
    (%mail-request
     "draft" (cdr request)
     (lambda (result problem)
       (cond [problem (%mail-report problem)]
             [else
              (%mail-compose-leave! name)
              (message "The message is kept as a draft.")])))))

(define-command (mail-compose-cancel)
  "Give up the message that this buffer holds."
  (unless (hash-table-contains? %mail-composing (buffer-name))
    (error "This buffer is not a message of mail."))
  (%mail-compose-leave! (buffer-name))
  (message "The message was not sent."))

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
  ;; which is fetched.
  (let* ((selected (%mail-selected))
         (name (car selected))
         (view (hash-table-ref %mail-lists name #f)))
    (when (null? (cdr selected)) (error "There is no message on this line."))
    (let ((uid (json-ref (car (cdr selected)) 'uid)))
      (if (and (equal? (buffer-name) %mail-message-buffer) %mail-shown-message
               (equal? (json-ref %mail-shown-message 'uid) uid))
          (use name view %mail-shown-message)
          (%mail-request
           "message"
           (json-object 'account (mail-list-account view)
                        'mailbox (json-ref (mail-list-mailbox view) 'id)
                        'uid uid)
           (lambda (result problem)
             (if problem (%mail-report problem) (use name view result))))))))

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
               (string-split (json-ref mail 'text "") "\n")))))

(define (%mail-answer-keys view mail)
  ;; What a request says of the message that is answered.
  (let ((id (%mail-get mail 'message_id)))
    (append
     (json-object 'answers (json-object 'mailbox (json-ref (mail-list-mailbox view) 'id)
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
     (let* ((address (mail-list-account view))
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
        (mail-list-account view) "" ""
        (%mail-prefixed "Fwd:" (json-ref mail 'subject ""))
        (string-append
         "\n\n---------- Forwarded message ----------\n"
         "From: " (%mail-addresses (json-ref mail 'from)) "\n"
         "Date: " (string-trim (%mail-date (json-ref mail 'date 0))) "\n"
         "Subject: " (json-ref mail 'subject "") "\n"
         "To: " (%mail-addresses (json-ref mail 'to)) "\n\n"
         (json-ref mail 'text "") "\n")
        (json-object)
        (if (and file (pair? (%mail-list (json-ref mail 'attachments)))) (list file) '()))))))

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
     (%mail-compose! (mail-list-account view)
                     (%mail-addresses (json-ref mail 'to))
                     (%mail-addresses (json-ref mail 'cc))
                     (json-ref mail 'subject "")
                     (json-ref mail 'text "")
                     (json-object 'draft_of
                                  (json-object 'mailbox (json-ref (mail-list-mailbox view) 'id)
                                               'uid (json-ref mail 'uid)))))))

(define-key 'mail-compose-mode "C-c C-c" 'mail-compose-send)
(define-key 'mail-compose-mode "C-c C-d" 'mail-compose-draft)
(define-key 'mail-compose-mode "C-c C-a" 'mail-compose-attach)
(define-key 'mail-compose-mode "C-c C-k" 'mail-compose-cancel)

;; The keys are those of mu4e where it has one for the thing, and u for
;; not read, where mu4e has the key that is help here. n, p and q are as
;; in the other lists of the editor.
(for-each
 (lambda (binding) (define-key 'mail-mode (car binding) (cadr binding)))
 '(("RET" mail-open-mailbox) ("g" mail-refresh) ("j" mail-jump) ("C" mail-compose)
   ("n" next-line) ("p" previous-line) ("q" previous-buffer)))

(for-each
 (lambda (binding) (define-key 'mail-list-mode (car binding) (cadr binding)))
 '(("RET" mail-open-message) ("g" mail-list-refresh) (">" mail-list-more)
   ("j" mail-jump) ("n" next-line) ("p" previous-line) ("q" mail)
   ("!" mail-mark-read) ("u" mail-mark-unread) ("+" mail-star) ("-" mail-unstar)
   ("r" mail-archive) ("d" mail-trash) ("S" mail-junk) ("m" mail-move)
   ("C" mail-compose) ("R" mail-reply) ("W" mail-reply-all) ("F" mail-forward)
   ("E" mail-edit-draft)))

(for-each
 (lambda (binding) (define-key 'mail-message-mode (car binding) (cadr binding)))
 '(("n" mail-next-message) ("p" mail-previous-message) ("q" mail-back-to-list)
   ("j" mail-jump) ("SPC" scroll-up-command) ("DEL" scroll-down-command)
   ("u" mail-mark-unread) ("+" mail-star) ("-" mail-unstar)
   ("r" mail-archive) ("d" mail-trash) ("S" mail-junk) ("m" mail-move)
   ("C" mail-compose) ("R" mail-reply) ("W" mail-reply-all) ("F" mail-forward)))

;;; The agenda of Org, and the dates that it is made of.
;;;
;;; The dates of Org are timestamps in the text: <2026-11-28 Sat 10:00>,
;;; active, and [2026-11-28 Sat], inactive, with a repeater (+1w) and a
;;; warning (-3d) after the date if it has them. A heading is scheduled or
;;; has a deadline by a line under it: SCHEDULED: <...> DEADLINE: <...>.
;;;
;;; C-c a shows the agenda: the days of a span, each with what is
;;; scheduled, due and dated on it, over the files of the
;;; org-agenda-files option; or a list of all that is still to do. In a
;;; file of Org, C-c C-s schedules the heading at point and C-c C-d gives
;;; it a deadline. A heading that repeats gets its next date when it is
;;; done, and goes back to its state to do.
;;;
;;; Days are numbers, counted from 1970-01-01 (date->day, day->date).
;;;
;;; The words that the user sees are in Simplified Technical English.

(module org-agenda
  (export today day-weekday day-add org-timestamp org-timestamp?
          org-timestamp-active? org-timestamp-day org-timestamp-start
          org-timestamp-end org-timestamp-repeater
          org-timestamp-warning org-timestamp-range-end
          org-timestamp-from org-timestamp-to org-timestamps-in
          org-parse-timestamp org-format-timestamp org-timestamp-on?
          org-timestamp-next org-read-date-string org-read-date
          org-entry org-entry? org-entry-file org-entry-category
          org-entry-pos org-entry-level org-entry-state
          org-entry-title org-entry-tags org-entry-scheduled
          org-entry-deadline org-entry-closed org-entry-timestamps
          org-entries-in org-agenda-file-list org-agenda-entries
          save-window-buffer org-set-planning!))

(define-option 'org-agenda-files '()
  "The files of Org that the agenda is made of: names of files and of
directories, whose files that end in .org are taken. A name that is not
absolute is in the directory of the org-directory option. With none, the
files of org-directory.")

(define-option 'org-agenda-span 7
  "How many days the agenda shows.")

(define-option 'org-agenda-start-on-weekday 1
  "The day of the week that the agenda starts on, from 1 for Monday to 7
for Sunday, if it shows 7 days or more; #f starts it today.")

(define-option 'org-deadline-warning-days 14
  "How many days before its deadline a heading is shown on today in the
agenda, where its deadline does not say otherwise with a warning as -3d.")

(set-face! 'org-agenda-structure 'fg 'blue 'bold #t)
(set-face! 'org-agenda-date 'fg 'cyan)
(set-face! 'org-agenda-date-today 'fg 'cyan 'bold #t)
(set-face! 'org-agenda-date-weekend 'fg 'fg-dim)
(set-face! 'org-scheduled 'fg 'green)
(set-face! 'org-scheduled-previously 'fg 'yellow)
(set-face! 'org-upcoming-deadline 'fg 'yellow-warmer)
(set-face! 'org-warning 'fg 'red 'bold #t)
(set-face! 'org-agenda-done 'fg 'fg-dim)
(set-face! 'org-agenda-category 'fg 'fg-dim)

;;; Days

(define (today)
  "The day of today, counted from 1970-01-01, in local time."
  (list-ref (current-date) 5))

(define (day-weekday day)
  "The day of the week of a day, from 1 for Monday to 7 for Sunday."
  (cadddr (day->date day)))

(define (day-add day count unit)
  "A day moved on by a count of units: 'day, 'week, 'month or 'year, or
the letters d, w, m and y of Org as chars. A month or year that has no
such day of the month gives its last day: a month on from 31 January is
the end of February."
  (case unit
    [(day #\d #\h) (+ day count)]
    [(week #\w) (+ day (* 7 count))]
    [(month #\m year #\y)
     (let* ((date (day->date day))
            (months (* count (if (memv unit '(month #\m)) 1 12)))
            (index (+ (* 12 (car date)) (- (cadr date) 1) months))
            (year (floor-quotient index 12))
            (month (+ (floor-remainder index 12) 1)))
       (date->day year month (min (caddr date) (days-in-month year month))))]
    [else (error "day-add: the unit is day, week, month or year:" unit)]))

;;; Timestamps

(define-record-type org-timestamp
  (%make-org-timestamp active day start end repeater warning range-end from to)
  org-timestamp?
  ;; Whether it is written in <> and so is in the agenda.
  (active org-timestamp-active?)
  (day org-timestamp-day)
  ;; The times of the day in minutes from midnight, or #f.
  (start org-timestamp-start)
  (end org-timestamp-end)
  ;; A list of the kind as a string ("+", "++" or ".+"), the count and
  ;; the unit as a char; or #f.
  (repeater org-timestamp-repeater)
  ;; A list of the count and the unit of the warning before a deadline, or
  ;; #f.
  (warning org-timestamp-warning)
  ;; The last day of a range <...>--<...>, or #f.
  (range-end org-timestamp-range-end)
  ;; Where it is in the text it was read from.
  (from org-timestamp-from)
  (to org-timestamp-to))

(set-documentation! 'org-timestamp? "Whether a value is a timestamp of Org, as org-timestamps-in reads them.")
(set-documentation! 'org-timestamp-active? "Whether a timestamp is written in <> and is so in the agenda.")
(set-documentation! 'org-timestamp-day "The day of a timestamp, counted from 1970-01-01.")
(set-documentation! 'org-timestamp-start "The time of a timestamp in minutes from midnight, or #f.")
(set-documentation! 'org-timestamp-end "The time that a timestamp ends at in minutes from midnight, or #f.")
(set-documentation! 'org-timestamp-repeater "How a timestamp repeats: a list of the kind, \"+\", \"++\" or \".+\", the count and the unit as a char; or #f.")
(set-documentation! 'org-timestamp-warning "The warning of a deadline: a list of the count and the unit as a char, or #f.")
(set-documentation! 'org-timestamp-range-end "The last day of a range of timestamps, or #f.")
(set-documentation! 'org-timestamp-from "Where a timestamp starts in the text that it was read from.")
(set-documentation! 'org-timestamp-to "Where a timestamp ends in the text that it was read from.")

(define %org-timestamp-regexp
  "([<\\[])(\\d{4})-(\\d{2})-(\\d{2})(?: +[^ \\d>\\]+.-]+)?(?: +(\\d{1,2}):(\\d{2})(?:-(\\d{1,2}):(\\d{2}))?)?((?: +(?:\\.\\+|\\+\\+|\\+|--|-)\\d+[hdwmy])*) *[>\\]]")

(define (%org-group text match index)
  (let ((group (list-ref match index)))
    (and group (apply substring text group))))

(define (%org-minutes text match hours minutes)
  (let ((h (%org-group text match hours)))
    (and h (+ (* 60 (string->number h))
              (string->number (%org-group text match minutes))))))

(define (%org-parse-modifiers text)
  ;; The repeater and the warning in the text after a date.
  (let loop ((parts (filter (lambda (part) (not (string-null? part)))
                            (string-split text #\space)))
             (repeater #f) (warning #f))
    (if (null? parts)
        (list repeater warning)
        (let* ((part (car parts))
               (match (regexp-search "^(\\.\\+|\\+\\+|\\+|--|-)(\\d+)([hdwmy])$" part)))
          (if (not match)
              (loop (cdr parts) repeater warning)
              (let ((kind (%org-group part match 1))
                    (count (string->number (%org-group part match 2)))
                    (unit (string-ref (%org-group part match 3) 0)))
                (if (string-prefix? "-" kind)
                    (loop (cdr parts) repeater (list count unit))
                    (loop (cdr parts) (list kind count unit) warning))))))))

(define (org-timestamps-in text #:optional (from 0))
  "The timestamps of Org in a text, from a position on (default 0), in
order, as org-timestamp records. A range <...>--<...> is one timestamp,
with its last day."
  (let loop ((at from) (found '()))
    (let ((match (regexp-search %org-timestamp-regexp text at)))
      (if (not match)
          (reverse found)
          (let* ((modifiers (%org-parse-modifiers (or (%org-group text match 9) "")))
                 (end (cadr (car match)))
                 ;; A second date right after -- ends a range.
                 (range (and (< (+ end 2) (string-length text))
                             (equal? (substring text end (+ end 2)) "--")
                             (let ((next (regexp-search %org-timestamp-regexp text (+ end 2))))
                               (and next (= (car (car next)) (+ end 2)) next))))
                 (day-of (lambda (match)
                           (date->day (string->number (%org-group text match 2))
                                      (string->number (%org-group text match 3))
                                      (string->number (%org-group text match 4)))))
                 (stamp (%make-org-timestamp
                         (equal? (%org-group text match 1) "<")
                         (day-of match)
                         (%org-minutes text match 5 6)
                         (%org-minutes text match 7 8)
                         (car modifiers)
                         (cadr modifiers)
                         (and range (day-of range))
                         (car (car match))
                         (if range (cadr (car range)) end))))
            (loop (org-timestamp-to stamp) (cons stamp found)))))))

(define (org-parse-timestamp text)
  "The first timestamp of Org in a text, as an org-timestamp record, or
#f if it has none."
  (let ((found (org-timestamps-in text)))
    (and (pair? found) (car found))))

(define (%org-time minutes)
  (string-append (number->string (quotient minutes 60)) ":"
                 (string-pad-left (number->string (remainder minutes 60)) 2 #\0)))

(define (org-format-timestamp day #:key start end repeater warning inactive)
  "A timestamp of Org for a day, as <2026-11-28 Sat>, with keywords after
the day: #:start and #:end, times in minutes from midnight;
#:repeater and #:warning, as org-timestamp-repeater and
org-timestamp-warning give them; and #:inactive #t for one in []."
  (string-append
   (if inactive "[" "<")
   (format-day day "%Y-%m-%d %a")
   (if start (string-append " " (%org-time start)) "")
   (if (and start end) (string-append "-" (%org-time end)) "")
   (if repeater
       (string-append " " (car repeater) (number->string (cadr repeater))
                      (string (caddr repeater)))
       "")
   (if warning
       (string-append " -" (number->string (car warning)) (string (cadr warning)))
       "")
   (if inactive "]" ">")))

(define (%org-timestamp-text stamp day)
  ;; A timestamp written again for another day, with all else kept.
  (org-format-timestamp day #:start (org-timestamp-start stamp) #:end (org-timestamp-end stamp)
                        #:repeater (org-timestamp-repeater stamp)
                        #:warning (org-timestamp-warning stamp)
                        #:inactive (not (org-timestamp-active? stamp))))

(define (org-timestamp-on? stamp day)
  "Whether a timestamp falls on a day: its own, a day of its range, or a
day that its repeater comes to after its own."
  (let ((first (org-timestamp-day stamp))
        (repeater (org-timestamp-repeater stamp))
        (last (org-timestamp-range-end stamp)))
    (cond
     [(< day first) #f]
     [(or (= day first) (and last (<= day last))) #t]
     [(not repeater) #f]
     [else
      (let ((count (max 1 (cadr repeater))) (unit (caddr repeater)))
        (case unit
          [(#\d #\h) (= 0 (remainder (- day first) count))]
          [(#\w) (= 0 (remainder (- day first) (* 7 count)))]
          [else
           ;; By months: the same day of the month, or the last of a
           ;; month that is shorter.
           (let loop ((next (day-add first count unit)) (steps 1))
             (cond [(> next day) #f]
                   [(= next day) #t]
                   [else (loop (day-add first (* count (+ steps 1)) unit) (+ steps 1))]))]))])))

(define (org-timestamp-next stamp)
  "The day that a timestamp that repeats goes to when what it is for is
done: on from its day once (+), as often as it takes to be after today
(++), or on from today (.+). Its own day if it does not repeat."
  (let ((repeater (org-timestamp-repeater stamp)) (day (org-timestamp-day stamp)))
    (if (not repeater)
        day
        (let ((kind (car repeater)) (count (max 1 (cadr repeater))) (unit (caddr repeater)))
          (cond
           [(equal? kind ".+") (day-add (today) count unit)]
           [(equal? kind "++")
            (let loop ((next (day-add day count unit)))
              (if (> next (today)) next (loop (day-add next count unit))))]
           [else (day-add day count unit)])))))

;;; Reading a date

(define %org-weekdays '("mon" "tue" "wed" "thu" "fri" "sat" "sun"))

(define (org-read-date-string text #:optional (default (today)))
  "The day and the time that a date as one types it says: a pair of the
day and the time in minutes from midnight, or #f for no time; #f if the
text says no date. Days are counted from the day given (default today):
\"\" is that day, \"+3\" three days after it, \"-1\" the day before,
\"+2w\", \"+1m\" and \"+1y\" weeks, months and years on, \"fri\" the next
Friday from it, the day itself counted, \"2026-12-24\" and \"12-24\"
a date, \"24\" a day of the month, the next one from it, and \"today\"
and \"tomorrow\" the days of their names. A time such as \"10:00\" or
\"9:30-11:00\" may go before or after."
  (let* ((base default)
         (time (regexp-search "(?:^| )(\\d{1,2}):(\\d{2})(?:-(\\d{1,2}):(\\d{2}))?(?: |$)" text))
         (start (and time (%org-minutes text time 1 2)))
         (end (and time (%org-minutes text time 3 4)))
         (rest (string-downcase
                (string-trim (if time
                                 (string-append (substring text 0 (car (car time))) " "
                                                (substring text (cadr (car time))
                                                           (string-length text)))
                                 text))))
         (base-date (day->date base))
         (day
          (cond
           [(string-null? rest) base]
           [(equal? rest "today") (today)]
           [(member rest '("tomorrow" "tom")) (+ (today) 1)]
           [(regexp-search "^([+-])(\\d+)([dwmy]?)$" rest)
            => (lambda (match)
                 (let ((count (string->number (%org-group rest match 2)))
                       (unit (let ((u (%org-group rest match 3)))
                               (if (string-null? u) #\d (string-ref u 0)))))
                   (day-add base (if (equal? (%org-group rest match 1) "-") (- count) count)
                            unit)))]
           [(regexp-search "^(\\d{4})-(\\d{1,2})-(\\d{1,2})$" rest)
            => (lambda (match)
                 (apply date->day (map (lambda (i) (string->number (%org-group rest match i)))
                                       '(1 2 3))))]
           [(regexp-search "^(\\d{1,2})-(\\d{1,2})$" rest)
            => (lambda (match)
                 (let* ((month (string->number (%org-group rest match 1)))
                        (day (string->number (%org-group rest match 2)))
                        (this (date->day (car base-date) month day)))
                   (if (< this base) (date->day (+ (car base-date) 1) month day) this)))]
           [(regexp-search "^(\\d{1,2})$" rest)
            => (lambda (match)
                 (let* ((day (string->number rest))
                        (this (date->day (car base-date) (cadr base-date) day)))
                   (if (< this base) (date->day (car base-date) (+ (cadr base-date) 1) day) this)))]
           [(find (lambda (name) (string-prefix? name rest)) %org-weekdays)
            => (lambda (name)
                 (let ((wanted (+ 1 (list-index (lambda (other) (equal? other name)) %org-weekdays))))
                   (+ base (modulo (- wanted (day-weekday base)) 7))))]
           [else #f])))
    (and day (list day start end))))

(define (org-read-date prompt #:optional (default (today)))
  "Asks for a date in the minibuffer, as org-read-date-string reads it,
and returns a list of the day and the times it starts and ends at in
minutes from midnight, each #f if none was given. RET alone takes the day
given (default today)."
  (let* ((base default)
         (text (read-string (string-append prompt "(" (format-day base "%Y-%m-%d %a")
                                           "; +3, fri, 12-24, 10:00): ")))
         (read (org-read-date-string text base)))
    (or read (error (string-append "Not a date: " text)))))

;;; Headings and their dates

(define-record-type org-entry
  (%make-org-entry file category pos level state title tags scheduled deadline closed stamps)
  org-entry?
  (file org-entry-file)
  (category org-entry-category)
  ;; Where the line of the heading starts.
  (pos org-entry-pos)
  (level org-entry-level)
  (state org-entry-state)
  (title org-entry-title)
  (tags org-entry-tags)
  ;; Timestamps of the planning line, or #f.
  (scheduled org-entry-scheduled)
  (deadline org-entry-deadline)
  (closed org-entry-closed)
  ;; The other active timestamps of the heading and the text under it.
  (stamps org-entry-timestamps))

(set-documentation! 'org-entry? "Whether a value is a heading of Org with its dates, as org-entries-in reads them.")
(set-documentation! 'org-entry-file "The file that a heading of Org is in, or #f.")
(set-documentation! 'org-entry-category "The category of a heading of Org: that of its file, by #+CATEGORY: or the name of the file.")
(set-documentation! 'org-entry-pos "Where the line of a heading of Org starts.")
(set-documentation! 'org-entry-level "The level of a heading of Org, from 1.")
(set-documentation! 'org-entry-state "The word for the state of a heading of Org, or #f.")
(set-documentation! 'org-entry-title "The title of a heading of Org, without its state and tags.")
(set-documentation! 'org-entry-tags "The tags of a heading of Org, as strings.")
(set-documentation! 'org-entry-scheduled "When a heading of Org is scheduled, as an org-timestamp, or #f.")
(set-documentation! 'org-entry-deadline "The deadline of a heading of Org, as an org-timestamp, or #f.")
(set-documentation! 'org-entry-closed "When a heading of Org was closed, as an org-timestamp, or #f.")
(set-documentation! 'org-entry-timestamps "The active timestamps of a heading of Org and the text under it, but for those of its planning line.")

(define %org-planning-regexp "^[ \\t]*(?:(?:SCHEDULED|DEADLINE|CLOSED):[ \\t]*[<\\[][^>\\]]*[>\\]][ \\t]*)+$")

(define (%org-planning-stamps line)
  ;; The timestamps of a planning line by their keywords: an alist.
  (let loop ((at 0) (found '()))
    (let ((match (regexp-search "(SCHEDULED|DEADLINE|CLOSED):[ \\t]*" line at)))
      (if (not match)
          found
          ;; What stands after the keyword is its timestamp only if it is
          ;; one: a keyword with something else in its brackets says
          ;; nothing.
          (let* ((after (cadr (car match)))
                 (stamps (org-timestamps-in line after))
                 (stamp (and (pair? stamps)
                             (= (org-timestamp-from (car stamps)) after)
                             (car stamps))))
            (if stamp
                (loop (org-timestamp-to stamp)
                      (cons (cons (%org-group line match 1) stamp) found))
                (loop after found)))))))

(define (org-entries-in text #:optional file)
  "The headings of a text of Org with their dates, in order, as org-entry
records. The optional argument is the file that the text is of, for the
entries to say."
  (let* ((category (let ((match (regexp-search "(?m)^#\\+CATEGORY:[ \\t]*(.+?)[ \\t]*$" text)))
                     (cond [match (%org-group text match 1)]
                           [file (let ((name (file-name-nondirectory file)))
                                   (if (string-suffix? ".org" name)
                                       (substring name 0 (- (string-length name) 4))
                                       name))]
                           [else ""])))
         (headings (org-headings-in text))
         (size (string-length text)))
    (let loop ((headings headings) (out '()))
      (if (null? headings)
          (reverse out)
          (let* ((start (car (car headings)))
                 (end (if (pair? (cdr headings)) (car (cadr headings)) size))
                 (line-end (or (string-search text "\n" start) size))
                 (parts (org-parse-heading (substring text start line-end)))
                 (next-end (if (< line-end size)
                               (or (string-search text "\n" (+ line-end 1)) size)
                               size))
                 (planning (and (< line-end end)
                                (let ((line (substring text (min size (+ line-end 1)) (min next-end end))))
                                  (and (regexp-search %org-planning-regexp line)
                                       (%org-planning-stamps line)))))
                 (body-from (if planning next-end start))
                 (stamps (filter org-timestamp-active?
                                 (if (> end body-from)
                                     (org-timestamps-in (substring text body-from end))
                                     '())))
                 (keyword (lambda (name)
                            (let ((found (and planning (assoc name planning))))
                              (and found (cdr found))))))
            (loop (cdr headings)
                  (cons (%make-org-entry file category start (car parts) (cadr parts)
                                         (caddr parts) (cadddr parts)
                                         (keyword "SCHEDULED") (keyword "DEADLINE")
                                         (keyword "CLOSED") stamps)
                        out)))))))

(define (org-agenda-file-list)
  "The files that the agenda is made of, as the org-agenda-files option
names them."
  (let* ((root (expand-file-name (option 'org-directory)))
         (names (let ((given (option 'org-agenda-files)))
                  (if (null? given) (list root) given))))
    (apply append
           (map (lambda (name)
                  (let ((path (expand-file-name name root)))
                    (cond
                     [(file-directory? path)
                      (map (lambda (entry) (expand-file-name (car entry) path))
                           (filter (lambda (entry)
                                     (and (eq? (cadr entry) 'file)
                                          (string-suffix? ".org" (car entry))
                                          (not (string-prefix? "." (car entry)))))
                                   (directory-entries path)))]
                     [(file-exists? path) (list path)]
                     [else '()])))
                names))))

(define (%org-agenda-text file)
  ;; The text of a file: that of its buffer if it is visited, else of the
  ;; file. A file whose bytes are not its text is read only when visited.
  (let ((buffer (%org-capture-buffer file)))
    (cond [buffer (buffer-string buffer)]
          [(or (file-handler file) (file-remote? file)) #f]
          [else (read-file file)])))

(define (org-agenda-entries)
  "The headings of all the files of the agenda, as org-entries-in reads
them."
  (apply append
         (map (lambda (file)
                (let ((text (%org-agenda-text file)))
                  (if text (org-entries-in text file) '())))
              (org-agenda-file-list))))

;;; What the agenda shows

;; An item of a day: the entry, the time in minutes or #f, a label such as
;; "Scheduled: ", the face of the label, and the time that it ends or #f.
(define (%org-agenda-items entries day)
  (let ((today (today)) (warn (option 'org-deadline-warning-days)))
    (apply append
           (map (lambda (entry)
                  (let* ((done? (org-done-state? (org-entry-state entry)))
                         (scheduled (org-entry-scheduled entry))
                         (deadline (org-entry-deadline entry))
                         (item (lambda (stamp label face)
                                 (list (list entry (and stamp (org-timestamp-start stamp))
                                             label (if done? 'org-agenda-done face)
                                             (and stamp (org-timestamp-end stamp)))))))
                    (append
                     (cond
                      [(not deadline) '()]
                      [(org-timestamp-on? deadline day) (item deadline "Deadline:  " 'org-warning)]
                      [(and (= day today) (not done?))
                       (let* ((due (org-timestamp-day deadline))
                              (left (- due today))
                              (warning (org-timestamp-warning deadline))
                              (before (if warning
                                          (- (day-add due (car warning) (cadr warning)) due)
                                          warn)))
                         (cond [(< left 0)
                                (item #f (string-append (number->string (- left)) " d. ago: ")
                                      'org-warning)]
                               [(<= left before)
                                (item #f (string-append "In " (number->string left) " d.: ")
                                      'org-upcoming-deadline)]
                               [else '()]))]
                      [else '()])
                     (cond
                      [(not scheduled) '()]
                      [(org-timestamp-on? scheduled day) (item scheduled "Scheduled: " 'org-scheduled)]
                      [(and (= day today) (not done?) (< (org-timestamp-day scheduled) today))
                       (item #f (string-append "Sched."
                                               (number->string (- today (org-timestamp-day scheduled)))
                                               "x: ")
                             'org-scheduled-previously)]
                      [else '()])
                     (apply append
                            (map (lambda (stamp)
                                   (if (org-timestamp-on? stamp day)
                                       (item stamp "" 'org-scheduled)
                                       '()))
                                 (org-entry-timestamps entry))))))
                entries))))

(define (%org-agenda-rank item)
  ;; Deadlines that are past or of the day first, then those to come, then
  ;; the rest.
  (case (cadddr item)
    [(org-warning) 0]
    [(org-upcoming-deadline) 1]
    [else 2]))

(define (%org-agenda-sort items)
  ;; Items with a time first, by time; then by %org-agenda-rank, in the
  ;; order of their files.
  (sort items
        (lambda (a b)
          (let ((ta (cadr a)) (tb (cadr b)))
            (cond [(and ta tb) (< ta tb)]
                  [ta #t]
                  [tb #f]
                  [else (< (%org-agenda-rank a) (%org-agenda-rank b))])))))

;;; The buffer of the agenda

(define %org-agenda-buffer "*Org Agenda*")

;; What the buffer shows: 'agenda from a day, or 'todo.
(define %org-agenda-view '(agenda #f))
;; The entry of each line of the buffer, from the first: an org-entry or #f.
(define %org-agenda-lines '())
;; The buffer that the window showed before the agenda.
(define %org-agenda-previous #f)

(define-major-mode org-agenda-mode special-mode "Org-Agenda"
  "The agenda of Org: the days of a span with what is scheduled, due and
dated on each, or a list of all that is still to do. n and p go to the
next and the line before, RET to the heading of the line and TAB shows it
in another window, t gives it its next state, f and b show the next and
the span before, . today, g makes the agenda anew, and q leaves it."
  (set-buffer-read-only! #t))

;; Its lines are things that are pressed, not text: the pointer is an
;; arrow over them.
(add-hook! 'org-agenda-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))

(define (%org-agenda-line entry time label #:optional end)
  ;; The text of the line of an item.
  (let* ((category (string-pad-right (string-append (org-entry-category entry) ":") 12))
         (time (cond [(not time) ""]
                     [end (string-append (string-pad-left (%org-time time) 5) "-"
                                         (string-pad-right (%org-time end) 5) " ")]
                     [else (string-append (string-pad-left (%org-time time) 5) "...... ")]))
         (state (if (org-entry-state entry) (string-append (org-entry-state entry) " ") ""))
         (tags (if (null? (org-entry-tags entry))
                   ""
                   (string-append "  :" (string-join (org-entry-tags entry) ":") ":"))))
    (string-append "  " category time
                   ;; A label is 12 wide, or as long as it is.
                   (cond [(string-null? label) ""]
                         [(< (string-length label) 12) (string-pad-right label 12)]
                         [else label])
                   state (org-entry-title entry) tags)))

(define (%org-agenda-start day)
  ;; The first day that the agenda shows for a day: the start of its week
  ;; if the span is a week or more and the option says a day.
  (let ((weekday (option 'org-agenda-start-on-weekday)))
    (if (and weekday (>= (option 'org-agenda-span) 7))
        (- day (modulo (- (day-weekday day) weekday) 7))
        day)))

(define (%org-agenda-lines-of-days start)
  ;; The lines of the agenda from a day: lists of the text, the entry or
  ;; #f, and the faces as lists of start, end and face.
  (let* ((span (option 'org-agenda-span))
         (entries (org-agenda-entries))
         (today (today))
         (week (lambda (day) (format-day day "W%V")))
         (title (string-append
                 (if (= span 7) "Week-agenda" (string-append (number->string span) "-day agenda"))
                 " (" (week start)
                 (if (equal? (week start) (week (+ start span -1)))
                     ""
                     (string-append "-" (week (+ start span -1))))
                 "):")))
    (cons (list title #f (list (list 0 (string-length title) 'org-agenda-structure)))
          (apply append
                 (map (lambda (offset)
                        (let* ((day (+ start offset))
                               (head (string-append
                                      (string-pad-right (format-day day "%A") 10)
                                      (format-day day " %e %B %Y")
                                      (if (= (day-weekday day) 1) (string-append " " (week day)) "")))
                               (face (cond [(= day today) 'org-agenda-date-today]
                                           [(> (day-weekday day) 5) 'org-agenda-date-weekend]
                                           [else 'org-agenda-date])))
                          (cons (list head #f (list (list 0 (string-length head) face)))
                                (map (lambda (item)
                                       (let* ((entry (car item))
                                              (line (%org-agenda-line entry (cadr item) (caddr item)
                                                                     (list-ref item 4)))
                                              ;; After the category, and the time
                                              ;; if there is one.
                                              (label-start (min (string-length line)
                                                                (+ 14 (if (cadr item) 12 0)))))
                                         (list line entry
                                               (list (list 2 14 'org-agenda-category)
                                                     (list label-start (string-length line)
                                                           (cadddr item))))))
                                     (%org-agenda-sort (%org-agenda-items entries day))))))
                      (iota span))))))

(define (%org-agenda-lines-of-todo)
  (let* ((entries (filter (lambda (entry)
                            (and (org-entry-state entry)
                                 (not (org-done-state? (org-entry-state entry)))))
                          (org-agenda-entries)))
         (title "Global list of TODO items of type: ALL"))
    (cons (list title #f (list (list 0 (string-length title) 'org-agenda-structure)))
          (map (lambda (entry)
                 (let ((line (%org-agenda-line entry #f "")))
                   (list line entry (list (list 2 14 'org-agenda-category)))))
               entries))))

(define (%org-agenda-draw!)
  ;; Fills the buffer of the agenda as the view says, with point on the
  ;; line it was on.
  (let* ((line (line-number-at-pos))
         (lines (if (eq? (car %org-agenda-view) 'todo)
                    (%org-agenda-lines-of-todo)
                    (%org-agenda-lines-of-days (cadr %org-agenda-view))))
         (offsets (let loop ((lines lines) (at 0) (out '()))
                    (if (null? lines)
                        (reverse out)
                        (loop (cdr lines) (+ at 1 (string-length (car (car lines)))) (cons at out))))))
    (set! %org-agenda-lines (map cadr lines))
    (%replace-buffer-text! (apply string-append (map (lambda (line) (string-append (car line) "\n")) lines)))
    (clear-faces!)
    (for-each (lambda (line offset)
                (for-each (lambda (face)
                            (add-face! (+ offset (car face)) (+ offset (cadr face)) (caddr face)))
                          (caddr line)))
              lines offsets)
    (goto-char (list-ref offsets (- (max 1 (min line (length lines))) 1)))))

(define (%org-agenda-show! view)
  (unless (equal? (buffer-name) %org-agenda-buffer)
    (set! %org-agenda-previous (buffer-name)))
  (set! %org-agenda-view view)
  (switch-to-buffer %org-agenda-buffer)
  (unless (eq? (major-mode) 'org-agenda-mode)
    (org-agenda-mode))
  (goto-char 0)
  (%org-agenda-draw!)
  ;; Point goes to today, if it is shown.
  (when (eq? (car view) 'agenda)
    (let ((at (string-search (buffer-string) (format-day (today) " %e %B %Y"))))
      (when at (goto-char (line-beginning-position at))))))

(define-command (org-agenda-list)
  "Show the agenda of the days of this week, or of the span that the
org-agenda-span option says: what is scheduled, due and dated on each day,
from the files of the org-agenda-files option."
  (%org-agenda-show! (list 'agenda (%org-agenda-start (today)))))

(define-command (org-todo-list)
  "Show all headings of the files of the agenda that are still to do."
  (%org-agenda-show! (list 'todo)))

(define-command (org-agenda)
  "Choose a view of the agenda of Org by a key: a for the days of this week,
t for all that is still to do."
  (let ((choice (car (key-menu "Agenda" '()
                               '(("a" "Agenda for the days" org-agenda-list)
                                 ("t" "All that is to do" org-todo-list))))))
    (call-command choice)))

(define (%org-agenda-here)
  (unless (eq? (major-mode) 'org-agenda-mode)
    (error "This is not the agenda"))
  (let ((index (- (line-number-at-pos) 1)))
    (or (and (< index (length %org-agenda-lines)) (list-ref %org-agenda-lines index))
        (error "No heading on this line"))))

(define (%org-agenda-visit entry)
  ;; Shows the heading of an entry in the selected window.
  (let ((file (org-entry-file entry)))
    (unless file (error "The heading is in no file"))
    (find-file file)
    ;; The mode of a file that was not open is set after the command; what
    ;; is done to it now needs it at once.
    (unless (eq? (major-mode) 'org-mode)
      (org-mode))
    ;; A heading outside the part that the buffer is narrowed to is gone
    ;; to all the same: the buffer is widened for it.
    (let ((pos (org-entry-pos entry)))
      (when (and (buffer-narrowed?) (or (< pos (point-min)) (>= pos (point-max))))
        (widen))
      ;; A heading that is folded away is shown, as point is on it.
      (goto-char (min pos (point-max))))))

(define-command (org-agenda-switch-to)
  "Go to the heading of this line of the agenda."
  (%org-agenda-visit (%org-agenda-here)))

(define-command (org-agenda-goto)
  "Show the heading of this line of the agenda in another window, and stay
in the agenda."
  (let ((entry (%org-agenda-here)) (window (selected-window)))
    (select-other-window)
    (%org-agenda-visit entry)
    (select-window window)))

(define-command (org-agenda-todo)
  "Give the heading of this line of the agenda its next state, as C-c C-t
does in its file, and make the agenda anew."
  (let ((entry (%org-agenda-here)))
    (save-window-buffer
     (lambda ()
       ;; In the whole text, and with the narrowing of its buffer put
       ;; back: a heading outside the narrowed part is still the one that
       ;; is changed.
       (find-file (or (org-entry-file entry) (error "The heading is in no file")))
       (unless (eq? (major-mode) 'org-mode)
         (org-mode))
       (save-restriction
         (%widen)
         (goto-char (min (org-entry-pos entry) (point-max)))
         (org-todo))))
    (%org-agenda-draw!)))

(define (save-window-buffer thunk)
  "Runs a procedure of no arguments and shows again in the selected window
the buffer that it showed before, with point where it was."
  (let ((buffer (buffer-name)) (at (point)))
    (unwind-protect
     (thunk)
     (when (member buffer (buffer-list))
       (switch-to-buffer buffer)
       (goto-char (min at (point-max)))))))

(define (%org-agenda-move count)
  (unless (eq? (car %org-agenda-view) 'agenda)
    (error "This view has no days"))
  (let ((span (option 'org-agenda-span)))
    (set! %org-agenda-view (list 'agenda (+ (cadr %org-agenda-view) (* count span))))
    (goto-char 0)
    (%org-agenda-draw!)))

(define-command (org-agenda-later)
  "Show the days after those that the agenda shows."
  (%org-agenda-move 1))

(define-command (org-agenda-earlier)
  "Show the days before those that the agenda shows."
  (%org-agenda-move -1))

(define-command (org-agenda-goto-today)
  "Show the days of today in the agenda, with point on today."
  (%org-agenda-show! (list 'agenda (%org-agenda-start (today)))))

(define-command (org-agenda-redo)
  "Make the agenda anew from the files as they are now."
  (%org-agenda-draw!))

(define-command (org-agenda-quit)
  "Leave the agenda, and show the buffer that was shown before it."
  (kill-buffer %org-agenda-buffer)
  (when (and %org-agenda-previous (member %org-agenda-previous (buffer-list)))
    (switch-to-buffer %org-agenda-previous)))

(for-each
 (lambda (binding) (define-key 'org-agenda-mode (car binding) (cadr binding)))
 '(("n" next-line) ("p" previous-line) ("RET" org-agenda-switch-to) ("TAB" org-agenda-goto)
   ("SPC" org-agenda-goto) ("t" org-agenda-todo) ("f" org-agenda-later)
   ("b" org-agenda-earlier) ("." org-agenda-goto-today) ("g" org-agenda-redo)
   ("r" org-agenda-redo) ("q" org-agenda-quit)))

(global-set-key "C-c a" 'org-agenda)

;;; Scheduling and deadlines

(define (%org-heading-here)
  (or (outline-current-heading) (error "Point is not under a heading")))

(define (%org-planning-line heading)
  ;; The start and end of the planning line under a heading, or #f.
  (let ((line-end (line-end-position (car heading))))
    (and (< line-end (point-max))
         (let* ((start (+ line-end 1))
                (end (line-end-position start)))
           (and (regexp-search %org-planning-regexp (buffer-substring start end))
                (cons start end))))))

(define (org-set-planning! keyword stamp)
  "Puts a timestamp, a string, after a keyword (\"SCHEDULED\", \"DEADLINE\"
or \"CLOSED\") in the planning line of the heading that point is under,
in place of the one that the keyword has. A planning line is made if
there is none. With #f for the timestamp, the keyword is taken out, and a
planning line left empty with it."
  (let* ((heading (%org-heading-here))
         (planning (%org-planning-line heading))
         (here (point)))
    (save-excursion
      (if (not planning)
          (when stamp
            (goto-char (line-end-position (car heading)))
            (insert "\n" keyword ": " stamp))
          (let* ((line (buffer-substring (car planning) (cdr planning)))
                 (match (regexp-search (string-append keyword ":[ \\t]*[<\\[][^>\\]]*[>\\]]") line))
                 (new (cond
                       [(and match stamp)
                        (string-append (substring line 0 (car (car match))) keyword ": " stamp
                                       (substring line (cadr (car match)) (string-length line)))]
                       [match
                        ;; What is before and after it, joined by a space if
                        ;; both have something.
                        (let ((parts (filter (lambda (part) (not (string-null? part)))
                                             (list (string-trim (substring line 0 (car (car match))))
                                                   (string-trim (substring line (cadr (car match))
                                                                           (string-length line)))))))
                          (string-join parts " "))]
                       [stamp (string-append (string-trim-right line) " " keyword ": " stamp)]
                       [else line])))
            (cond
             [(string-null? (string-trim new))
              ;; The line and the break before it go.
              (delete-region (- (car planning) 1) (cdr planning))]
             [(not (equal? new line))
              (delete-region (car planning) (cdr planning))
              (goto-char (car planning))
              (insert new)]))))
    (goto-char (min here (point-max)))))

(define (%org-plan keyword what)
  (if (prefix-arg-given?)
      (begin (org-set-planning! keyword #f)
             (message (string-append "The " what " was taken out")))
      (let* ((heading (%org-heading-here))
             (planning (%org-planning-line heading))
             (old (and planning
                       (let ((found (assoc keyword (%org-planning-stamps
                                                    (buffer-substring (car planning) (cdr planning))))))
                         (and found (cdr found)))))
             (read (org-read-date (string-append (if (equal? keyword "DEADLINE") "Deadline" "Schedule")
                                                 " ")
                                  (if old (org-timestamp-day old) (today))))
             (stamp (org-format-timestamp (car read) #:start (cadr read) #:end (caddr read)
                                          #:repeater (and old (org-timestamp-repeater old))
                                          #:warning (and old (org-timestamp-warning old)))))
        (org-set-planning! keyword stamp)
        (message (string-append (if (equal? keyword "DEADLINE") "Deadline " "Scheduled ") stamp)))))

(define-command (org-schedule)
  "Schedule the heading that point is under for a day, which is asked for:
its line SCHEDULED: gets that day. With a prefix argument, the schedule is
taken out."
  (%org-plan "SCHEDULED" "schedule"))

(define-command (org-deadline)
  "Give the heading that point is under a deadline, which is asked for: its
line DEADLINE: gets that day. With a prefix argument, the deadline is
taken out."
  (%org-plan "DEADLINE" "deadline"))

(define-command (org-time-stamp)
  "Insert a date as Org writes it, such as <2026-11-26 Thu>: the date is
asked for, and RET alone takes today."
  (let ((read (org-read-date "Date ")))
    (insert (org-format-timestamp (car read) #:start (cadr read) #:end (caddr read)))))

;; A heading that repeats is not done when it is done: its dates go on to
;; the next time, and it goes back to the state it was in.
(define (%org-repeat start old new)
  (when (and (org-done-state? new) (not (org-done-state? old)))
    (let* ((line-end (line-end-position start))
           (planning (and (< line-end (point-max))
                          (let* ((from (+ line-end 1)) (to (line-end-position from)))
                            (and (regexp-search %org-planning-regexp (buffer-substring from to))
                                 (cons from to)))))
           (stamps (if planning
                       (filter org-timestamp-repeater
                               (org-timestamps-in (buffer-substring (car planning) (cdr planning))))
                       '())))
      (when (pair? stamps)
        (let ((line (buffer-substring (car planning) (cdr planning))))
          (save-excursion
            ;; From the last, so that the places of the others hold.
            (for-each (lambda (stamp)
                        (let ((at (+ (car planning) (org-timestamp-from stamp))))
                          (delete-region at (+ (car planning) (org-timestamp-to stamp)))
                          (goto-char at)
                          (insert (%org-timestamp-text stamp (org-timestamp-next stamp)))))
                      (reverse stamps))))
        (org-set-state! start (or old (car (car (option 'org-todo-keywords)))))
        (message (string-append "The next time is "
                                (format-day (org-timestamp-next (car stamps)) "%Y-%m-%d %a")))))))

(add-hook! 'org-todo-state-change-hook %org-repeat)

(for-each
 (lambda (binding) (define-key 'org-mode (car binding) (cadr binding)))
 '(("C-c C-s" org-schedule) ("C-c C-d" org-deadline)))

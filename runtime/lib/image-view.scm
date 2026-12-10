;;; A picture alone in a buffer, to look at closely.
;;;
;;; view-image shows the picture of a file in a buffer of image-mode: all
;;; of it, as large as the window has room for. + and - make it larger and
;;; smaller, also larger than it is, and the arrow keys move over a picture
;;; that the window does not show all of. find-file comes here for a file
;;; that is a picture, and view-image-at-point for the picture of the line
;;; that point is on, in any buffer that shows pictures: one with
;;; inline-images-mode, or of a mode that says where its pictures are with
;;; define-image-source.
;;;
;;; The work is the editor's: set-image-view! says at what size and around
;;; which point a picture is looked at, and image-view what is seen.
;;;
;;; The words that the user sees are in Simplified Technical English.

(define-option 'image-zoom-step 1.25
  "How many times larger + makes a picture in image-mode, and - smaller.")

;; What each buffer of image-mode shows, by its name: a list of the file,
;; the number of the picture, the size that was asked for (0 is the size
;; that fits), and the rows and columns that the picture has room for.
(define %image-views (make-hash-table))

(define (%image-state) (hash-table-ref %image-views (buffer-name) #f))

(define-major-mode image-mode special-mode "Image"
  "Major mode of a buffer that shows one picture, to look at it closely.
At first all of the picture shows, no larger than it is. + and - make it
larger and smaller, 1 shows it at its own size, and 0 shows all of it
again. The arrow keys, or C-f, C-b, C-n and C-p, move over a picture that
the window does not show all of; SPC and DEL move a window down and up. o
opens the file with the program of the desktop, and q closes the buffer. A
terminal shows no pictures: there, only o is of use.")

;; A picture is no text to put point in: the pointer is an arrow over it.
(add-hook! 'image-mode-hook (lambda () (set-local! 'pointer-shape 'arrow)))

(define (%image-buffer-name path)
  ;; The name of the buffer of a file: that of the file, or all of its
  ;; path where another file of that name is shown.
  (let* ((short (string-append "*" (file-name-nondirectory path) "*"))
         (state (hash-table-ref %image-views short #f)))
    (if (and state (not (equal? (car state) path)))
        (string-append "*" (abbreviate-file-name path) "*")
        short)))

(define (%image-room)
  ;; The rows and columns that the picture of the current buffer has room
  ;; for: the smallest of the windows that show the buffer, less the line of
  ;; text.
  (let ((windows (buffer-windows (buffer-name))))
    (if (null? windows)
        (cons (max 1 (- (window-height) 1)) (window-width))
        (cons (max 1 (- (apply min (map window-height windows)) 1))
              (apply min (map window-width windows))))))

(define (%image-note zoom)
  ;; What the mode line says of the size.
  (set-mode-line-text!
   (if (= zoom 0)
       "all"
       (string-append (number->string (exact (round zoom))) "%"))))

(define (%image-show! path zoom at)
  ;; Makes the current buffer show the picture of a file, at a size and
  ;; around a point: a pair of x and y, or #f.
  (let ((room (%image-room)))
    (%replace-buffer-text!
     (string-append
      (abbreviate-file-name path) "\n"
      (if (frame-draws-images?)
          ""
          "This frame does not show pictures. Press o to open the file with another program.\n")))
    (let ((id (add-image! 0 path (car room) (cdr room))))
      (if at
          (set-image-view! id zoom (car at) (cdr at))
          (set-image-view! id zoom))
      (hash-table-set! %image-views (buffer-name)
                       (list path id zoom (car room) (cdr room))))
    (%image-note zoom)))

(define (view-image file)
  "Shows the picture of a file alone in a buffer of image-mode, in the
selected window: a PNG, JPEG, WebP or GIF file on this host. A file that is
shown already is shown as it was left."
  (let* ((path (expand-file-name file))
         (name (%image-buffer-name path)))
    (unless (file-exists? path)
      (error (string-append (abbreviate-file-name path) " is not there")))
    (switch-to-buffer name)
    (unless (%image-state)
      (image-mode)
      (set-buffer-directory! (file-name-directory path))
      (%image-show! path 0 #f))))

(define (%image-seen)
  ;; The state of the current buffer and what is seen of its picture: an
  ;; error where there is nothing to do.
  (let ((state (or (%image-state) (error "This buffer does not show a picture."))))
    (cons state (image-view (cadr state)))))

(define (%image-zoom! zoom)
  ;; Looks at the picture of the current buffer at a size, around the point
  ;; that is in the middle now.
  (let* ((state (car (%image-seen)))
         (zoom (if (= zoom 0) 0 (max 1 (min 3200 zoom)))))
    (set-image-view! (cadr state) zoom)
    (hash-table-set! %image-views (buffer-name)
                     (cons (car state) (cons (cadr state) (cons zoom (cdddr state)))))
    (%image-note zoom)))

(define (%image-zoom-by factor)
  (let ((seen (cdr (%image-seen))))
    (if seen
        (%image-zoom! (* (car seen) factor))
        (message "The picture is not shown."))))

(define-command (image-zoom-in)
  "Make the picture larger: by the image-zoom-step option."
  (%image-zoom-by (option 'image-zoom-step)))

(define-command (image-zoom-out)
  "Make the picture smaller: by the image-zoom-step option."
  (%image-zoom-by (/ 1.0 (option 'image-zoom-step))))

(define-command (image-zoom-fit)
  "Show all of the picture, as large as the window has room for and no
larger than it is."
  (%image-zoom! 0))

(define-command (image-zoom-actual)
  "Show the picture at its own size: a pixel of the screen for each pixel
of the file."
  (%image-zoom! 100))

(define (%image-move across down)
  ;; Moves over the picture by parts of what the window shows of it.
  (let* ((found (%image-seen))
         (state (car found))
         (seen (cdr found)))
    (when seen
      (let ((zoom (car seen))
            (x (+ (cadr seen) (* across (list-ref seen 3))))
            (y (+ (caddr seen) (* down (list-ref seen 4)))))
        (set-image-view! (cadr state) zoom
                         (max 0 (exact (round x)))
                         (max 0 (exact (round y))))
        ;; The size that fitted is now a size that was asked for.
        (hash-table-set! %image-views (buffer-name)
                         (cons (car state) (cons (cadr state) (cons zoom (cdddr state)))))
        (%image-note zoom)))))

(define-command (image-move-left)
  "Show what is to the left in the picture."
  (%image-move -0.25 0))

(define-command (image-move-right)
  "Show what is to the right in the picture."
  (%image-move 0.25 0))

(define-command (image-move-up)
  "Show what is above in the picture."
  (%image-move 0 -0.25))

(define-command (image-move-down)
  "Show what is below in the picture."
  (%image-move 0 0.25))

(define-command (image-page-up)
  "Show the part of the picture above the one that shows."
  (%image-move 0 -0.9))

(define-command (image-page-down)
  "Show the part of the picture below the one that shows."
  (%image-move 0 0.9))

(define-command (image-open-externally)
  "Open the file of the picture with the program of the desktop."
  (browse-url (car (car (%image-seen)))))

(define-command (image-quit)
  "Close the buffer of the picture."
  (kill-buffer))

(for-each
 (lambda (binding) (define-key 'image-mode (car binding) (cadr binding)))
 '(("+" image-zoom-in) ("=" image-zoom-in) ("-" image-zoom-out)
   ("0" image-zoom-fit) ("1" image-zoom-actual)
   ("<left>" image-move-left) ("<right>" image-move-right)
   ("<up>" image-move-up) ("<down>" image-move-down)
   ("C-b" image-move-left) ("C-f" image-move-right)
   ("C-p" image-move-up) ("C-n" image-move-down)
   ("SPC" image-page-down) ("DEL" image-page-up)
   ("o" image-open-externally) ("q" image-quit)))

;; A window that changed its size has another room for its picture.
(define (%image-fit-windows)
  (for-each
   (lambda (name)
     (when (member name (buffer-list))
       (with-current-buffer name
         (let* ((state (%image-state))
                (room (%image-room)))
           (unless (and (= (car room) (list-ref state 3))
                        (= (cdr room) (list-ref state 4)))
             (let ((seen (image-view (cadr state))))
               (%image-show! (car state) (caddr state)
                             (and seen (cons (cadr seen) (caddr seen))))))))))
   (hash-table-keys %image-views)))

(add-hook! 'window-size-change-hook %image-fit-windows)

(add-hook! 'kill-buffer-hook
  (lambda (name) (hash-table-delete! %image-views name)))
(add-hook! 'rename-buffer-hook
  (lambda (old new) (move-buffer-key! %image-views old new)))

;;; The picture at point

(define %image-sources (make-hash-table))

(define (define-image-source mode source)
  "Says where the picture at point is in the buffers of a major mode, and
of the modes derived from it, for view-image-at-point. The source is a
procedure of no arguments that returns the name of the file of the picture
that point is at in the current buffer, or #f if there is none. Without a
source, the picture is the one that is shown under the line of point, or
the one that the line names for inline-images-mode."
  (hash-table-set! %image-sources mode source))

(define (image-at-point)
  "The name of the file of the picture that point is at, or #f: what the
mode says with define-image-source, or the picture under the line of point,
or the first picture that the line names for inline-images-mode."
  (let* ((source (mode-lookup %image-sources))
         (start (line-beginning-position))
         (end (line-end-position))
         (here? (lambda (pos) (and (<= start pos) (<= pos end)))))
    (or (and source (source))
        (let ((shown (find (lambda (image) (here? (cadr image))) (buffer-images))))
          (and shown (caddr shown)))
        (let* ((finder (mode-lookup %image-finders))
               (named (and finder
                           (find (lambda (found)
                                   (and (here? (car found))
                                        (image-file-name? (expand-file-name (cdr found)))))
                                 (finder)))))
          (and named (expand-file-name (cdr named)))))))

(define-command (view-image-at-point)
  "Show the picture of the line that point is on alone in a buffer, to
look at it closely: see image-mode."
  (let ((file (image-at-point)))
    (if file
        (view-image file)
        (error "There is no picture here."))))

(define-command (view-image-at-mouse)
  "Put point where the button was pressed, and show the picture there alone
in a buffer if there is one."
  (call-command 'mouse-set-point)
  (let ((file (image-at-point)))
    (when file (view-image file))))

;;; Files that are pictures

;; By what they hold and not by their names: a picture without a suffix is
;; shown, and text that is called a picture is read as text.
(for-each
 (lambda (type) (define-file-viewer type view-image))
 '("image/png" "image/jpeg" "image/gif" "image/webp"))

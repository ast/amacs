;;; The kill ring and the system clipboard.
;;;
;;; Kills go to the clipboard, and what another program copied is yanked
;;; with `C-y`. These options say how the two go together, as in Emacs.

(define-option 'select-enable-clipboard #t
  "Whether kills and copies go to the system clipboard and `C-y` yanks what another program put there.")

(define-option 'select-enable-primary #t
  "Whether text selected with the pointer becomes the primary selection, which the middle button pastes.")

(define-option 'save-interprogram-paste-before-kill #t
  "Whether text that another program put on the clipboard is saved on the kill ring before a kill replaces it, so that `M-y` can still reach it.")

(define-option 'kill-do-not-save-duplicates #t
  "Whether a kill or copy of text equal to the newest kill ring entry is left out of the ring.")

(define-option 'kill-ring-max 120
  "How many entries the kill ring holds; the oldest are dropped. 0 means the default.")

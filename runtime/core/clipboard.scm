;;; The kill ring and the system clipboard.
;;;
;;; Kills and copies go to the system clipboard, and what another program
;;; copies goes on the kill ring as soon as it is copied, so that `C-y`
;;; yanks it and the ring is a history of what was copied, here and
;;; elsewhere. The window keeps the clipboard: with no window open there
;;; is none, and kills stay on the ring.

(define-option 'select-enable-clipboard #t
  "Whether kills and copies go to the system clipboard, and what another program copies goes on the kill ring.")

(define-option 'select-enable-primary #t
  "Whether the region becomes the primary selection, which the middle button pastes: at once when it is made with the pointer, and after a moment when it is made with the keys.")

(define-option 'kill-do-not-save-duplicates #t
  "Whether a kill or copy of text equal to the newest kill ring entry is left out of the ring.")

(define-option 'kill-ring-max 120
  "How many entries the kill ring holds; the oldest are dropped. 0 means the default.")

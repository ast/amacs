;;; Diffs and patches, as `diff -u` and git write them, read by rules.

(define-rule-language "diff"
  #:rules
  '(("^(?:diff|index|new file|deleted file|old mode|new mode|similarity|rename|copy|Binary files|Only in) .*"
     prose-metadata)
    ("^(?:---|\\+\\+\\+) .*" heading-2)
    ("^(@@[^@]*@@)(.*)" (1 heading) (2 function-name))
    ("^\\+.*" diff-added)
    ("^-.*" diff-removed)
    ;; The letters that git puts before a patch.
    ("^(From|Date|Subject|Signed-off-by|Co-authored-by)(:) "
     (1 property) (2 delimiter))
    ("^\\\\ .*" comment)))

(define-language-mode diff-mode text-mode "Diff" "diff" 8)

(for-each
 (lambda (suffix) (add-auto-mode! suffix 'diff-mode))
 '(".diff" ".patch" ".rej"))

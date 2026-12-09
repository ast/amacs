;;; Files of recipes for just. Its grammar cannot be built with the
;;; grammars of the editor, so the language is read by rules: the lines
;;; outside the recipes well, the lines of a recipe as far as a line
;;; alone says what it is, and not as the shell script that most are.

(define-rule-language "just"
  #:comment "#"
  #:rules
  '(;; In a recipe: the program that runs it, what is put in from
    ;; outside, and the marks before a line that say how it is run.
    ("^\\s+#!.*" preprocessor)
    ("^\\s+([@-]+)" (1 operator))
    ("^\\s*#.*" comment)
    ("\\{\\{\\{\\{" escape)
    ("(\\{\\{)([^}]*)(\\}\\})" (1 bracket) (2 variable-name) (3 bracket))
    ;; Outside: attributes, settings, variables, and the first lines of
    ;; recipes with their parameters and what they depend on.
    ("^(\\[)([^\\]]*)(\\])" (1 bracket) (2 preprocessor) (3 bracket))
    ("^(set)\\s+([\\w-]+)" (1 keyword) (2 property))
    ("^(export)\\s+([\\w-]+)\\s*(:=)" (1 keyword) (2 variable-name) (3 operator))
    ("^(alias|export|import\\??|mod\\??|unexport)\\b" (1 keyword))
    ("^([\\w-]+)\\s*(:=)" (1 variable-name) (2 operator))
    ("^(@?)([A-Za-z_][\\w-]*)(?:[^:\"'`]|\"[^\"]*\"|'[^']*')*?(:)"
     (1 operator) (2 function-name) (3 delimiter))
    ("\"\"\"|'''" string)
    ("\"(?:[^\"\\\\]|\\\\.)*\"" string)
    ("'[^']*'" string)
    ("`[^`]*`" code)
    ("\\b(if|else|assert|true|false)\\b" (1 keyword))
    ("\\b([a-z_]+)\\(" (1 function-call))
    ("\\$\\{[^}]*\\}|\\$\\w+" variable-name)
    (":=|==|!=|=~|&&|\\|\\||[+/]" operator)))

(define-language-mode just-mode prog-mode "Just" "just" 4)

(for-each
 (lambda (name) (add-auto-mode! name 'just-mode))
 '("justfile" "Justfile" ".justfile" ".just"))
(add-interpreter-mode! "just" 'just-mode)

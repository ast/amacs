;;; Major modes for programming and configuration languages.
;;;
;;; A mode sets the language of its buffer, which gives it syntax
;;; highlighting and indentation, and how far a level of indentation goes.

;; Defines a major mode for a language:
;;
;;   (define-language-mode rust-mode prog-mode "Rust" "rust" 4)
;;
;; The arguments are the mode, its parent, its name on the mode line, the
;; language and the indentation offset. Forms after them run when the mode
;; is selected.
(define-syntax define-language-mode
  (syntax-rules ()
    [(_ name parent pretty language offset body ...)
     (define-major-mode name parent pretty
       (string-append "Major mode for " pretty ".")
       (set-buffer-language! language)
       (set-local! 'indent-offset offset)
       body ...)]))

;;; Languages that are read by rules
;;;
;;; The languages above have grammars, which are part of the editor. A
;;; format that has none is given a language here, by rules, and a mode
;;; for it with `define-language-mode` as any other. `conf.scm`, beside
;;; this file, is the model.

(define (%rule rule)
  (cons (car rule)
        (map (lambda (paint) (if (pair? paint) paint (list 0 paint)))
             (cdr rule))))

(define (define-rule-language name . properties)
  "Defines a language that is read by rules, where the languages that are
part of the editor have grammars, or defines one anew:

  (define-rule-language \"gitignore\"
    'comment \"#\"
    'rules '((\"^#.*\" comment)
             (\"^(!)?(.*/)$\" (1 operator) (2 type))
             (\"[*?]\" operator)))

After the name come keys and values: `comment` is what starts a comment
that runs to the end of the line, for the commands that comment lines
out, and `rules` is a list of rules. A rule is a regular expression, in
the syntax of `regexp-search`, and how to draw what it matches: a kind of
syntax for the whole match, or lists of the number of a group and the
kind for that group. The kinds are the names of the faces that draw them:
comment, string, keyword, number, constant, type, property, operator,
function-name, builtin, heading and so on.

A line is read from its start. Of the rules, the one that matches first
in what is left of the line takes its match, the earlier of two that
match at the same place, and the reading goes on after it. A rule with
no kind takes its match and draws nothing, which keeps other rules from
that text. No rule sees more than one line: ^ and $ are the ends of the
line.

Buffers in a language that is defined anew are drawn by the new rules at
once, so the rules can be tried out by evaluating the definition."
  (%define-rule-language name
                         (property-ref properties 'comment)
                         (map %rule (property-ref properties 'rules '()))))

;; For languages that are indented with one tab per level.
(define (%indent-with-tabs!)
  (set-local! 'indent-tabs-mode #t)
  (set-local! 'indent-offset (option 'tab-width)))

(define-language-mode c-mode prog-mode "C" "c" 2)
(define-language-mode c++-mode prog-mode "C++" "cpp" 2)
(define-language-mode cmake-mode prog-mode "CMake" "cmake" 2)
(define-language-mode css-mode prog-mode "CSS" "css" 2)
(define-language-mode devicetree-mode prog-mode "Devicetree" "devicetree" 8
  (%indent-with-tabs!))
(define-language-mode dockerfile-mode prog-mode "Dockerfile" "dockerfile" 4)
(define-language-mode emacs-lisp-mode prog-mode "ELisp" "elisp" 2)
(define-language-mode go-mode prog-mode "Go" "go" 8
  (%indent-with-tabs!))
(define-language-mode html-mode prog-mode "HTML" "html" 2)
(define-language-mode js-mode prog-mode "JavaScript" "javascript" 2)
(define-language-mode json-mode prog-mode "JSON" "json" 2)
(define-language-mode makefile-mode prog-mode "Makefile" "make" 8
  (%indent-with-tabs!))
(define-language-mode markdown-mode text-mode "Markdown" "markdown" 4)
(define-language-mode nix-mode prog-mode "Nix" "nix" 2)
(define-language-mode org-mode text-mode "Org" "org" 2)
(define-language-mode python-mode prog-mode "Python" "python" 4)
(define-language-mode rust-mode prog-mode "Rust" "rust" 4)
(define-language-mode scheme-mode prog-mode "Scheme" "scheme" 2)
(define-language-mode sh-mode prog-mode "Shell" "bash" 4)
(define-language-mode terraform-mode prog-mode "Terraform" "hcl" 2)
;; conf-mode itself has a language too: see conf.scm.
(define-language-mode toml-mode conf-mode "TOML" "toml" 2)
(define-language-mode tsx-mode prog-mode "TSX" "tsx" 2)
(define-language-mode typescript-mode prog-mode "TypeScript" "typescript" 2)
(define-language-mode yaml-mode conf-mode "YAML" "yaml" 2)

(for-each
 (lambda (entry) (add-auto-mode! (car entry) (car (cdr entry))))
 '((".c" c-mode) (".h" c-mode)
   (".cc" c++-mode) (".cpp" c++-mode) (".cxx" c++-mode) (".ino" c++-mode)
   (".hh" c++-mode) (".hpp" c++-mode) (".hxx" c++-mode)
   ("CMakeLists.txt" cmake-mode) (".cmake" cmake-mode)
   (".css" css-mode)
   (".dts" devicetree-mode) (".dtsi" devicetree-mode) (".dtso" devicetree-mode)
   ("Dockerfile" dockerfile-mode) ("Containerfile" dockerfile-mode)
   (".dockerfile" dockerfile-mode)
   (".el" emacs-lisp-mode)
   (".go" go-mode)
   (".html" html-mode) (".htm" html-mode)
   (".js" js-mode) (".mjs" js-mode) (".cjs" js-mode)
   (".json" json-mode) (".jsonl" json-mode)
   ("flake.lock" json-mode) ("deno.lock" json-mode)
   (".tfstate" json-mode) (".tfstate.backup" json-mode)
   ("Makefile" makefile-mode) ("makefile" makefile-mode)
   ("GNUmakefile" makefile-mode) (".mk" makefile-mode)
   (".md" markdown-mode) (".markdown" markdown-mode)
   (".nix" nix-mode)
   (".org" org-mode)
   (".py" python-mode)
   (".rs" rust-mode)
   (".scm" scheme-mode) (".ss" scheme-mode) (".sld" scheme-mode)
   (".sh" sh-mode) (".bash" sh-mode) (".zsh" sh-mode)
   (".bashrc" sh-mode) (".bash_profile" sh-mode) (".profile" sh-mode)
   (".zshrc" sh-mode) (".zshenv" sh-mode) (".zprofile" sh-mode)
   (".envrc" sh-mode) ("PKGBUILD" sh-mode)
   (".tf" terraform-mode) (".tfvars" terraform-mode) (".hcl" terraform-mode)
   (".tofu" terraform-mode)
   (".toml" toml-mode) ("Cargo.lock" toml-mode) ("uv.lock" toml-mode)
   ("poetry.lock" toml-mode)
   (".tsx" tsx-mode) (".jsx" tsx-mode)
   (".ts" typescript-mode)
   (".yaml" yaml-mode) (".yml" yaml-mode) (".clang-format" yaml-mode)))

;; The programs that the first line of a script can name.
(for-each
 (lambda (entry) (add-interpreter-mode! (car entry) (car (cdr entry))))
 '(("sh" sh-mode) ("bash" sh-mode) ("zsh" sh-mode) ("dash" sh-mode)
   ("ksh" sh-mode) ("ash" sh-mode)
   ("python" python-mode) ("pypy" python-mode)
   ("node" js-mode) ("nodejs" js-mode) ("bun" js-mode)
   ("deno" typescript-mode)
   ("guile" scheme-mode) ("scheme" scheme-mode)
   ("make" makefile-mode)
   ("nix" nix-mode)))

;; Dockerfile.dev and the like.
(add-auto-mode-function!
 (lambda (file line)
   (let ((base (file-name-nondirectory file)))
     (and (or (string-prefix? "Dockerfile." base)
              (string-prefix? "Containerfile." base))
          'dockerfile-mode))))

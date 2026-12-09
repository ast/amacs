;;; Configuration files of the formats that have no grammar: each is a
;;; language that is read by rules (`define-rule-language`) and a mode.
;;;
;;; To add a format, define its language and its mode and say which files
;;; are in it, as is done here. To change how one is drawn, evaluate its
;;; definition with other rules: buffers in it follow at once.

;; Rules that several of the formats share.
(define %conf-string-rules
  '(("\"(?:[^\"\\\\]|\\\\.)*\"" string)
    ("'[^']*'" string)))

(define %conf-value-rules
  '(("\\b((?i:true|false|yes|no|on|off|none|null))(?:$|[\\s,;)\\]])" (1 constant))
    ("\\$\\{[^}]*\\}|\\$\\w+|%[a-zA-Z]\\b" variable-name)
    ;; A number, with the unit of a size or of a time, that stands alone.
    ("\\b((?:0x[0-9a-fA-F]+|\\d+(?:\\.\\d+)?)(?:[kKmMgGtT]i?[bB]?|ms|us|s|min|h|d|%)?)(?:$|[\\s,;)\\]])"
     (1 number))))

;; Sections in brackets, keys before = or :, comments after # or ; at the
;; start of a line. Units of systemd, .desktop files, .gitconfig,
;; .editorconfig and the .ini files of Windows are all of this kind.
(define-rule-language "ini"
  #:comment "#"
  #:rules
  (append
   '(("^\\s*[#;].*" comment)
     ("^\\s*(\\[)([^\\]]*)(\\])"
      (1 bracket) (2 type) (3 bracket))
     ("^\\s*([^=:\\s\\[][^=:]*?)\\s*(=|:)" (1 property) (2 operator)))
   %conf-string-rules
   %conf-value-rules
   '(("\\s[#;].*" comment))))

;; What is left when nothing is known of a file but that it sets things:
;; comments after #, or after ; or // at the start of a line, sections in
;; brackets, and a key first on the line, with = or : or only a space
;; before what it is set to.
(define-rule-language "conf"
  #:comment "#"
  #:rules
  (append
   '(("^\\s*(?:#|;|//).*" comment)
     ("^\\s*(\\[)([^\\]]*)(\\])\\s*$"
      (1 bracket) (2 type) (3 bracket))
     ("^\\s*([\\w.@/-]+)\\s*(=|:)(?:\\s|$)" (1 property) (2 operator))
     ("^\\s*([\\w.@/-]+)(=)" (1 property) (2 operator))
     ("^\\s*([A-Za-z_][\\w.-]*)(?:\\s|$)" (1 property))
     ("[{}]" bracket))
   %conf-string-rules
   %conf-value-rules
   '(("\\s#.*" comment))))

;; Patterns of files for git to leave alone, and for others that took
;; the format: docker, ripgrep, nix.
(define-rule-language "gitignore"
  #:comment "#"
  #:rules
  '(("^#.*" comment)
    ("\\\\." escape)
    ("^!" keyword)
    ("\\*\\*|[*?]" operator)
    ("\\[[^\\]]*\\]" regexp)
    ("/" delimiter)))

;; Tables of cron: five fields of time, or a word after @, then in the
;; tables of the system a user, then a command. Lines that set variables.
(define-rule-language "crontab"
  #:comment "#"
  #:rules
  '(("^\\s*#.*" comment)
    ("^\\s*(\\w+)\\s*(=)" (1 property) (2 operator))
    ("^\\s*(@\\w+)" (1 keyword))
    ("^\\s*((?:[-\\d*/,A-Za-z]+\\s+){4}[-\\d*/,A-Za-z]+)" (1 number))
    ("\"(?:[^\"\\\\]|\\\\.)*\"" string)
    ("'[^']*'" string)
    ("\\$\\{[^}]*\\}|\\$\\w+" variable-name)
    ("&&|\\|\\||[|;&<>]+" operator)))

;; Rules of udev: keys that are matched and keys that are set, with
;; operators between each key and its string.
(define-rule-language "udev"
  #:comment "#"
  #:rules
  '(("^\\s*#.*" comment)
    ("\"(?:[^\"\\\\]|\\\\.)*\"" string)
    ("\\b(GOTO|LABEL|IMPORT|RUN|PROGRAM|OPTIONS)\\b" (1 keyword))
    ("\\b([A-Z_]+)(\\{)([^}]*)(\\})"
     (1 property) (2 bracket) (3 constant) (4 bracket))
    ("\\b[A-Z_]+\\b" property)
    ("==|!=|\\+=|-=|:=|=" operator)
    ("\\\\$" escape)))

(define-language-mode ini-mode conf-mode "Ini" "ini" 2)
(define-language-mode gitignore-mode conf-mode "Gitignore" "gitignore" 2)
(define-language-mode crontab-mode conf-mode "Crontab" "crontab" 8)
(define-language-mode udev-rules-mode conf-mode "Udev" "udev" 4)

;; conf-mode is the parent of these and of the modes for TOML and YAML,
;; which set languages of their own; chosen for itself it has the
;; language of what is left.
(add-hook! 'conf-mode-hook
           (lambda ()
             (when (eq? (major-mode) 'conf-mode)
               (set-buffer-language! "conf")
               (set-local! 'indent-offset 4))))

(for-each
 (lambda (entry) (add-auto-mode! (car entry) (car (cdr entry))))
 '((".ini" ini-mode) (".cfg" ini-mode) (".desktop" ini-mode)
   (".editorconfig" ini-mode) (".gitconfig" ini-mode)
   (".gitmodules" ini-mode) (".gitattributes" conf-mode)
   (".npmrc" ini-mode) (".flake8" ini-mode) ("setup.cfg" ini-mode)
   ;; Units of systemd, and what else it reads.
   (".service" ini-mode) (".socket" ini-mode) (".timer" ini-mode)
   (".target" ini-mode) (".mount" ini-mode) (".automount" ini-mode)
   (".path" ini-mode) (".slice" ini-mode) (".scope" ini-mode)
   (".swap" ini-mode) (".network" ini-mode) (".netdev" ini-mode)
   (".link" ini-mode) (".nspawn" ini-mode) (".container" ini-mode)
   (".gitignore" gitignore-mode) (".dockerignore" gitignore-mode)
   (".ignore" gitignore-mode) (".rgignore" gitignore-mode)
   (".fdignore" gitignore-mode) (".git-blame-ignore-revs" conf-mode)
   ("crontab" crontab-mode) (".cron" crontab-mode)
   (".rules" udev-rules-mode)
   (".conf" conf-mode) (".cnf" conf-mode) (".properties" conf-mode)
   (".env" conf-mode) ("config" conf-mode)))

(add-auto-mode-function!
 (lambda (file line)
   (cond
     ;; What systemd reads is of the kind of its units, whatever the
     ;; name: journald.conf, and the pieces under unit.d directories.
     [(regexp-search "/systemd/.*\\.conf$" file) 'ini-mode]
     [(regexp-search "/cron\\.d/[^/]+$|/crontabs/[^/]+$" file) 'crontab-mode]
     [(regexp-search "/\\.git/config$|/git/config$" file) 'ini-mode]
     [(regexp-search "/\\.git/info/exclude$|/git/ignore$" file) 'gitignore-mode]
     [(regexp-search "(?:^|/)\\.env\\.[^/]+$" file) 'conf-mode]
     [else #f])))

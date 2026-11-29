;;; bench.el --- what Emacs is given for the comparison  -*- lexical-binding: t -*-
;; What Emacs is given for the comparison: nothing of a user's, tree-sitter
;; for Rust as amacs has it, and no questions.
(setq inhibit-startup-screen t
      ring-bell-function 'ignore
      large-file-warning-threshold nil
      make-backup-files nil
      auto-save-default nil
      create-lockfiles nil)
(add-to-list 'auto-mode-alist '("\\.rs\\'" . rust-ts-mode))
(setq warning-minimum-level :emergency)

//! Languages that are read by rules: `define-rule-language` of
//! `runtime/modes/languages.scm`, and the languages defined with it in
//! `runtime/modes/conf.scm`, `just.scm` and `diff.scm`.

mod common;

use common::Harness;

/// The text of the current buffer with each highlighted run written as
/// `«kind|text»`.
const MARKED: &str = r#"
(define (marked)
  (let loop ((pos 0) (open #f) (out '()))
    (if (>= pos (point-max))
        (apply string-append (reverse (if open (cons "»" out) out)))
        (let* ((c (buffer-substring pos (+ pos 1)))
               (kind (and (not (string=? c "\n")) (syntax-at pos)))
               (out (if (equal? kind open)
                        out
                        (let ((out (if open (cons "»" out) out)))
                          (if kind (cons (string-append "«" kind "|") out) out)))))
          (loop (+ pos 1) kind (cons c out))))))"#;

/// A string as Scheme writes it, read back.
fn unwritten(written: &str) -> String {
    let inner = written
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("{written} is not a string"));
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            other => out.push(other),
        }
    }
    out
}

fn harness() -> Harness {
    let mut h = Harness::new(80, 12);
    h.eval(MARKED);
    h
}

/// A text as a buffer in a mode draws it.
fn marked(h: &mut Harness, mode: &str, text: &str) -> String {
    h.eval(&format!(
        "(switch-to-buffer \"sample\") (erase-buffer) ({mode})"
    ));
    h.paste(text);
    h.redisplay();
    unwritten(&h.eval("(marked)"))
}

fn assert_marked(h: &mut Harness, mode: &str, text: &str, expected: &str) {
    let found = marked(h, mode, text);
    assert!(
        found.contains(expected.trim_end()),
        "in {mode}:\n{found}\nis not\n{expected}"
    );
}

#[test]
fn a_unit_of_systemd_is_read_as_ini() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "ini-mode",
        "# A service\n[Unit]\nDescription=amacs, \"an editor\" ; said after\n\
         ExecStart=/usr/bin/amacs --socket=%t/main.sock\nRestartSec=5s\nPrivateTmp=yes\n\
         Restart=on-failure\n",
        "«comment|# A service»\n\
         «bracket|[»«type|Unit»«bracket|]»\n\
         «property|Description»«operator|=»amacs, «string|\"an editor\"»«comment| ; said after»\n\
         «property|ExecStart»«operator|=»/usr/bin/amacs --socket=«variable-name|%t»/main.sock\n\
         «property|RestartSec»«operator|=»«number|5s»\n\
         «property|PrivateTmp»«operator|=»«constant|yes»\n\
         «property|Restart»«operator|=»on-failure\n",
    );
}

#[test]
fn a_file_of_settings_of_no_known_format_is_read_as_conf() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "conf-mode",
        "# Allowed\nPort 22\nPermitRootLogin no\nkey = \"a # b\" # why\nmax_size: 10M\nserver {\n",
        "«comment|# Allowed»\n\
         «property|Port» «number|22»\n\
         «property|PermitRootLogin» «constant|no»\n\
         «property|key» «operator|=» «string|\"a # b\"»«comment| # why»\n\
         «property|max_size»«operator|:» «number|10M»\n\
         «property|server» «bracket|{»\n",
    );
    assert_eq!(h.eval("(buffer-language)"), "\"conf\"");
    // The modes that are derived from conf-mode have languages of their own.
    h.eval("(toml-mode)");
    assert_eq!(h.eval("(buffer-language)"), "\"toml\"");
}

#[test]
fn patterns_of_files_to_ignore() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "gitignore-mode",
        "# Output\n/target/\n*.py[cod]\n!keep.pyc\n\\#literal\n",
        "«comment|# Output»\n\
         «delimiter|/»target«delimiter|/»\n\
         «operator|*».py«regexp|[cod]»\n\
         «keyword|!»keep.pyc\n\
         «escape|\\#»literal\n",
    );
}

#[test]
fn recipes_for_just() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "just-mode",
        "# Recipes\nset shell := [\"bash\", \"-c\"]\nexport LOG := \"x.log\"\nprofile := env(\"P\", \"dev\")\n\n\
         [private]\nbuild target=\"all\": clean\n    @cargo build --profile {{profile}}\n    # in the recipe\n",
        "«comment|# Recipes»\n\
         «keyword|set» «property|shell» «operator|:=» [«string|\"bash\"», «string|\"-c\"»]\n\
         «keyword|export» «variable-name|LOG» «operator|:=» «string|\"x.log\"»\n\
         «variable-name|profile» «operator|:=» «function-call|env»(«string|\"P\"», «string|\"dev\"»)\n\n\
         «bracket|[»«preprocessor|private»«bracket|]»\n\
         «function-name|build» target=\"all\"«delimiter|:» clean\n    \
         «operator|@»cargo build --profile «bracket|{{»«variable-name|profile»«bracket|}}»\n\
         «comment|    # in the recipe»\n",
    );
}

#[test]
fn a_diff() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "diff-mode",
        "diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n@@ -1,3 +1,3 @@ fn main() {\n fn main() {\n-    old();\n+    new();\n",
        "«prose-metadata|diff --git a/m.rs b/m.rs»\n\
         «heading-2|--- a/m.rs»\n\
         «heading-2|+++ b/m.rs»\n\
         «heading|@@ -1,3 +1,3 @@»«function-name| fn main() {»\n \
         fn main() {\n\
         «diff-removed|-    old();»\n\
         «diff-added|+    new();»\n",
    );
}

#[test]
fn rules_of_udev_and_tables_of_cron() {
    let mut h = harness();
    assert_marked(
        &mut h,
        "udev-rules-mode",
        "ACTION==\"add\", ATTR{idVendor}==\"0bda\", RUN+=\"/bin/true\"\n",
        "«property|ACTION»«operator|==»«string|\"add\"», \
         «property|ATTR»«bracket|{»«constant|idVendor»«bracket|}»«operator|==»«string|\"0bda\"», \
         «keyword|RUN»«operator|+=»«string|\"/bin/true\"»\n",
    );
    assert_marked(
        &mut h,
        "crontab-mode",
        "MAILTO=root\n31 10 * * * root /usr/bin/update >> /var/log/x.log\n@reboot root true\n",
        "«property|MAILTO»«operator|=»root\n\
         «number|31 10 * * *» root /usr/bin/update «operator|>>» /var/log/x.log\n\
         «keyword|@reboot» root true\n",
    );
}

#[test]
fn a_language_is_defined_by_rules_and_defined_anew() {
    let mut h = harness();
    h.eval(
        r#"(define-rule-language "shout"
             #:comment "--"
             #:rules '(("--.*" comment)
                      ("\"[^\"]*\"" string)
                      ("^(\\w+)(!)" (1 keyword) (2 operator))
                      ("`[^`]*`")
                      ("\\d+" number)))
           (define-language-mode shout-mode prog-mode "Shout" "shout" 2)"#,
    );
    assert_marked(
        &mut h,
        "shout-mode",
        "run! 12 \"3 -- 4\" `5` -- 6\n",
        "«keyword|run»«operator|!» «number|12» «string|\"3 -- 4\"» `5` «comment|-- 6»\n",
    );
    // The lines of the buffer are commented out with what the language says.
    assert_eq!(h.eval("(buffer-language)"), "\"shout\"");
    // Defined anew, the language draws the buffers that are in it at once.
    h.eval(r#"(define-rule-language "shout" #:rules '(("\\d+" constant)))"#);
    h.redisplay();
    assert_eq!(
        unwritten(&h.eval("(marked)")),
        "run! «constant|12» \"«constant|3» -- «constant|4»\" `«constant|5»` -- «constant|6»\n"
    );
}

#[test]
fn what_is_wrong_with_a_rule_is_said() {
    let mut h = harness();
    let report = |h: &mut Harness, definition: &str| {
        unwritten(&h.eval(&format!(
            "(guard (e (#t (error-object-message e))) {definition} \"defined\")"
        )))
    };
    let rules = |rules: &str| format!("(define-rule-language \"bad\" #:rules '{rules})");
    assert!(report(&mut h, &rules(r#"(("(" comment))"#)).contains("The rule \"(\""));
    assert!(
        report(&mut h, &rules(r#"(("a" colourful))"#))
            .contains("colourful is not a kind of syntax")
    );
    assert!(report(&mut h, &rules(r#"(("a" (1 comment)))"#)).contains("has no group 1"));
    // The languages that have grammars are not defined anew.
    assert!(
        report(&mut h, "(define-rule-language \"rust\" #:rules '())")
            .contains("part of the editor")
    );
}

#[test]
fn a_block_of_code_in_markdown_is_read_by_the_rules_of_its_language() {
    let mut h = harness();
    let found = marked(
        &mut h,
        "markdown-mode",
        "Text\n\n```ini\n[Unit]\nType=notify\n```\n",
    );
    assert!(
        found.contains("«bracket|[»«type|Unit»«bracket|]»"),
        "{found}"
    );
    assert!(
        found.contains("«property|Type»«operator|=»notify"),
        "{found}"
    );
}

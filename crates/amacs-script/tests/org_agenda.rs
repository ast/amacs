//! Dates of Org and the agenda, which are written in Scheme:
//! `runtime/lib/org-agenda.scm`.

mod common;

use common::Harness;

fn eval_string(h: &mut Harness, code: &str) -> String {
    let shown = h.eval(code);
    serde_json::from_str(&shown).unwrap_or(shown)
}

/// A timestamp of a day so many days from today, as Org writes it.
fn day(h: &mut Harness, offset: i64, more: &str) -> String {
    let stamp = eval_string(
        h,
        &format!("(format-day (+ (today) {offset}) \"%Y-%m-%d %a\")"),
    );
    format!("<{stamp}{more}>")
}

/// An editor whose agenda is made of a directory of files of Org.
fn setup() -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(80, 30);
    h.eval(&format!(
        "(set-option! 'org-directory {:?})
         (set-option! 'org-agenda-files '(\"tasks\"))
         (set-option! 'org-agenda-start-on-weekday #f)
         (set-option! 'org-todo-keywords '((\"TODO\" \"WAIT\") (\"DONE\")))",
        dir.path().display().to_string()
    ));
    std::fs::create_dir(dir.path().join("tasks")).unwrap();
    (h, dir)
}

#[test]
fn days_are_counted_and_written() {
    let mut h = Harness::new(60, 8);
    assert_eq!(h.eval("(date->day 1970 1 1)"), "0");
    assert_eq!(
        h.eval("(day->date (date->day 2026 11 28))"),
        "(2026 11 28 6)"
    );
    // Months and days out of range count on.
    assert_eq!(
        h.eval("(day->date (date->day 2026 13 1))"),
        h.eval("(day->date (date->day 2027 1 1))")
    );
    assert_eq!(h.eval("(day->date (date->day 2024 3 0))"), "(2024 2 29 4)");
    assert_eq!(
        h.eval("(day->date (day-add (date->day 2026 1 31) 1 'month))"),
        "(2026 2 28 6)"
    );
    assert_eq!(
        h.eval("(format-day (date->day 2026 11 28) \"%Y-%m-%d %a\")"),
        "\"2026-11-28 Sat\""
    );
    assert_eq!(h.eval("(parse-time \"1970-01-01T00:01:00Z\")"), "60");
    assert_eq!(h.eval("(parse-time \"yesterday\")"), "#f");
    assert_eq!(h.eval("(= (list-ref (current-date) 5) (today))"), "#t");
}

#[test]
fn timestamps_are_read_and_written() {
    let mut h = Harness::new(60, 8);
    h.eval(
        r#"(define stamps (org-timestamps-in "x <2026-11-28 Sat 10:00-11:30 +1w -2d> [2026-01-01 Thu] <2026-12-01 Tue>--<2026-12-03 Thu>"))"#,
    );
    assert_eq!(h.eval("(length stamps)"), "3");
    assert_eq!(
        h.eval(
            "(let ((s (car stamps))) (list (org-timestamp-active? s) (org-timestamp-start s) \
             (org-timestamp-end s) (org-timestamp-repeater s) (org-timestamp-warning s) \
             (org-timestamp-from s)))"
        ),
        "(#t 600 690 (\"+\" 1 #\\w) (2 #\\d) 2)"
    );
    assert_eq!(h.eval("(org-timestamp-active? (cadr stamps))"), "#f");
    assert_eq!(
        h.eval("(- (org-timestamp-range-end (caddr stamps)) (org-timestamp-day (caddr stamps)))"),
        "2"
    );
    assert_eq!(
        h.eval(
            "(org-format-timestamp (date->day 2026 11 28) #:start 570 #:end 600 \
             #:repeater '(\".+\" 2 #\\d) #:warning '(3 #\\d))"
        ),
        "\"<2026-11-28 Sat 9:30-10:00 .+2d -3d>\""
    );
    // A repeater brings a timestamp to later days.
    h.eval("(define weekly (org-parse-timestamp \"<2026-11-02 Mon +1w>\"))");
    assert_eq!(
        h.eval(
            "(map (lambda (d) (org-timestamp-on? weekly (date->day 2026 11 d))) '(1 2 9 10 16))"
        ),
        "(#f #t #t #f #t)"
    );
    h.eval("(define monthly (org-parse-timestamp \"<2026-01-31 Sat +1m>\"))");
    assert_eq!(
        h.eval("(org-timestamp-on? monthly (date->day 2026 2 28))"),
        "#t"
    );
}

#[test]
fn dates_are_read_as_they_are_typed() {
    let mut h = Harness::new(60, 8);
    // From Saturday 2026-11-28.
    h.eval("(define base (date->day 2026 11 28))");
    let read = |h: &mut Harness, text: &str| {
        h.eval(&format!(
            "(let ((r (org-read-date-string {text:?} base))) \
             (and r (cons (format-day (car r) \"%Y-%m-%d\") (cdr r))))"
        ))
    };
    assert_eq!(read(&mut h, ""), "(\"2026-11-28\" #f #f)");
    assert_eq!(read(&mut h, "+3"), "(\"2026-12-01\" #f #f)");
    assert_eq!(read(&mut h, "-1"), "(\"2026-11-27\" #f #f)");
    assert_eq!(read(&mut h, "+2w"), "(\"2026-12-12\" #f #f)");
    assert_eq!(read(&mut h, "+1m"), "(\"2026-12-28\" #f #f)");
    assert_eq!(read(&mut h, "fri"), "(\"2026-12-04\" #f #f)");
    assert_eq!(read(&mut h, "sat"), "(\"2026-11-28\" #f #f)");
    assert_eq!(read(&mut h, "12-24"), "(\"2026-12-24\" #f #f)");
    assert_eq!(read(&mut h, "1-15"), "(\"2027-01-15\" #f #f)");
    assert_eq!(read(&mut h, "5"), "(\"2026-12-05\" #f #f)");
    assert_eq!(read(&mut h, "2027-03-01 10:30"), "(\"2027-03-01\" 630 #f)");
    assert_eq!(read(&mut h, "9:00-9:15 mon"), "(\"2026-11-30\" 540 555)");
    assert_eq!(read(&mut h, "never"), "#f");
}

#[test]
fn the_agenda_shows_what_is_on_each_day() {
    let (mut h, dir) = setup();
    let ago = day(&mut h, -2, "");
    let soon = day(&mut h, 3, "");
    let tomorrow = day(&mut h, 1, " 9:30-9:45");
    let weekly = day(&mut h, -7, " +1w");
    let past = day(&mut h, -1, "");
    std::fs::write(
        dir.path().join("tasks/inbox.org"),
        format!(
            "* Inbox\n** TODO Call back\nSCHEDULED: {ago}\n** TODO Taxes :money:\nDEADLINE: {soon}\n\
             ** TODO Water plants\nSCHEDULED: {weekly}\n** DONE Old\nSCHEDULED: {ago}\n\
             * Standup\n{tomorrow}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tasks/work.org"),
        format!("#+CATEGORY: job\n* WAIT Review\nDEADLINE: {past}\n* Notes\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("tasks/other.txt"), "* TODO Not Org\n").unwrap();

    h.keys("C-c a");
    assert_eq!(h.prompt(), "Agenda:");
    h.keys("a");
    assert_eq!(h.eval("(buffer-name)"), "\"*Org Agenda*\"");
    let text = h.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "Week-agenda (".to_owned() + &lines[0][13..],
        "{text}"
    );
    // Today first, as the week starts today here.
    let today = eval_string(&mut h, "(format-day (today) \"%A\")");
    assert!(lines[1].starts_with(&today), "{text}");
    assert_eq!(
        &lines[2..6],
        [
            "  job:        1 d. ago:   WAIT Review",
            "  inbox:      In 3 d.:    TODO Taxes  :money:",
            "  inbox:      Sched.2x:   TODO Call back",
            "  inbox:      Scheduled:  TODO Water plants",
        ],
        "{text}"
    );
    assert!(
        lines[7].starts_with("  inbox:       9:30-9:45  Standup"),
        "{text}"
    );
    assert!(
        text.contains("  inbox:      Deadline:   TODO Taxes  :money:"),
        "{text}"
    );
    assert_eq!(text.matches("Water plants").count(), 1, "{text}");
    assert!(!text.contains("Old"), "{text}");
    assert!(!text.contains("Not Org"), "{text}");
    // Point is on today.
    assert_eq!(h.eval("(line-number-at-pos)"), "2");

    // The next week has the next time of what repeats.
    h.keys("f");
    assert!(h.text().contains("Water plants"), "{}", h.text());
    assert!(!h.text().contains("Call back"), "{}", h.text());
    // The week before has what was scheduled in it, and what repeats on
    // its first day.
    h.keys("b b");
    assert!(
        h.text().contains("Scheduled:  TODO Call back"),
        "{}",
        h.text()
    );
    assert_eq!(h.text().matches("Water plants").count(), 1, "{}", h.text());
    h.keys(".");
    assert_eq!(h.eval("(line-number-at-pos)"), "2");

    // RET goes to the heading of the line, and q leaves the agenda.
    h.keys("n n RET");
    assert_eq!(h.eval("(buffer-name)"), "\"inbox.org\"");
    assert_eq!(
        eval_string(&mut h, "(buffer-substring (point) (line-end-position))"),
        "** TODO Taxes :money:"
    );
    h.keys("C-c a t");
    let text = h.text();
    assert!(text.starts_with("Global list of TODO items"), "{text}");
    assert_eq!(text.lines().count(), 5, "{text}");
    assert!(text.contains("  job:        WAIT Review"), "{text}");
    h.keys("q");
    assert_eq!(h.eval("(buffer-name)"), "\"inbox.org\"");
    assert_eq!(h.eval("(member \"*Org Agenda*\" (buffer-list))"), "#f");
}

#[test]
fn a_state_is_changed_from_the_agenda_and_a_repeat_goes_on() {
    let (mut h, dir) = setup();
    h.eval("(set-option! 'org-todo-keywords '((\"TODO\") (\"DONE\")))");
    let weekly = day(&mut h, 0, " +1w");
    let next = day(&mut h, 7, " +1w");
    let file = dir.path().join("tasks/inbox.org");
    std::fs::write(
        &file,
        format!("* TODO Water plants\nSCHEDULED: {weekly}\n* TODO Write\n"),
    )
    .unwrap();
    h.keys("C-c a a n t");
    // Done, and so on to the next week, and to do again.
    assert!(h.echo().starts_with("The next time is "), "{}", h.echo());
    assert_eq!(h.eval("(buffer-name)"), "\"*Org Agenda*\"");
    assert_eq!(
        eval_string(&mut h, "(buffer-string \"inbox.org\")"),
        format!("* TODO Water plants\nSCHEDULED: {next}\n* TODO Write\n")
    );
    // A heading that does not repeat goes on to its next state.
    h.eval("(with-current-buffer \"inbox.org\" (goto-char (point-max)) (insert \"* Plain\\n\"))");
    h.eval("(with-current-buffer \"inbox.org\" (goto-char 0) (org-set-state! (string-search (buffer-string) \"* TODO Write\") \"DONE\"))");
    assert!(eval_string(&mut h, "(buffer-string \"inbox.org\")").contains("* DONE Write"),);
}

#[test]
fn headings_are_scheduled_and_given_deadlines() {
    let (mut h, _dir) = setup();
    h.eval(r#"(switch-to-buffer "notes.org") (org-mode)"#);
    h.paste("* TODO One\ntext\n* Two\n");
    h.keys("M-< C-n");
    let monday = eval_string(
        &mut h,
        "(org-format-timestamp (car (org-read-date-string \"mon\")))",
    );
    h.keys("C-c C-s");
    assert!(h.prompt().starts_with("Schedule ("), "{}", h.prompt());
    h.type_text("mon").keys("RET");
    assert_eq!(
        h.text(),
        format!("* TODO One\nSCHEDULED: {monday}\ntext\n* Two\n")
    );
    // A deadline goes on the same line, and the schedule is changed in
    // place.
    h.keys("C-c C-d");
    h.type_text("2030-01-02").keys("RET");
    h.keys("C-c C-s");
    h.type_text("2030-01-01 10:00").keys("RET");
    assert_eq!(
        h.text(),
        "* TODO One\nSCHEDULED: <2030-01-01 Tue 10:00> DEADLINE: <2030-01-02 Wed>\ntext\n* Two\n"
    );
    // With a prefix argument they are taken out, and the line with them.
    h.keys("C-u C-c C-s");
    assert_eq!(
        h.text(),
        "* TODO One\nDEADLINE: <2030-01-02 Wed>\ntext\n* Two\n"
    );
    h.keys("C-u C-c C-d");
    assert_eq!(h.text(), "* TODO One\ntext\n* Two\n");
    // The entries say so too.
    h.keys("C-c C-d");
    h.type_text("2030-01-02").keys("RET");
    assert_eq!(
        h.eval(
            "(map (lambda (e) (list (org-entry-title e) \
             (and (org-entry-deadline e) (format-day (org-timestamp-day (org-entry-deadline e)) \"%F\")))) \
             (org-entries-in (buffer-string)))"
        ),
        "((\"One\" \"2030-01-02\") (\"Two\" #f))"
    );
}

#[test]
fn dates_that_are_wrong_or_long_past_do_not_stop_the_agenda() {
    let (mut h, dir) = setup();
    let old = day(&mut h, -1200, "");
    std::fs::write(
        dir.path().join("tasks/inbox.org"),
        format!(
            "* TODO Wrong\nSCHEDULED: <tomorrow>\n* TODO Half\nDEADLINE: <2026-1-5> SCHEDULED: {old}\n\
             * TODO Ancient\nSCHEDULED: {old}\n* TODO Late\nDEADLINE: {old}\n"
        ),
    )
    .unwrap();
    h.keys("C-c a a");
    let text = h.text();
    assert!(text.contains("Sched.1200x: TODO Ancient"), "{text}");
    assert!(text.contains("Sched.1200x: TODO Half"), "{text}");
    assert!(text.contains("1200 d. ago: TODO Late"), "{text}");
    assert!(!text.contains("Wrong"), "{text}");
    // The label has its face from where it starts.
    h.eval("(goto-char (string-search (buffer-string) \"Sched.1200x: TODO Ancient\"))");
    h.keys("C-c a t");
    assert_eq!(h.text().lines().count(), 5, "{}", h.text());
}

#[test]
fn a_state_is_changed_in_a_buffer_that_is_narrowed_elsewhere() {
    let (mut h, dir) = setup();
    h.eval("(set-option! 'org-todo-keywords '((\"TODO\") (\"DONE\")))");
    let today = day(&mut h, 0, "");
    let file = dir.path().join("tasks/inbox.org");
    std::fs::write(
        &file,
        format!("* TODO Milk\nSCHEDULED: {today}\n* TODO Project\ntext\n"),
    )
    .unwrap();
    h.eval(&format!("(find-file {:?})", file.display().to_string()));
    h.eval("(goto-char (string-search (buffer-string) \"* TODO Project\")) (outline-narrow-to-subtree)");
    h.keys("C-c a a n t");
    let text = eval_string(&mut h, "(buffer-string \"inbox.org\")");
    assert!(text.starts_with("* DONE Milk\n"), "{text}");
    assert!(text.contains("* TODO Project\n"), "{text}");
    // The narrowing is as it was.
    assert_eq!(
        eval_string(
            &mut h,
            "(with-current-buffer \"inbox.org\" (buffer-substring (point-min) (point-max)))"
        ),
        "* TODO Project\ntext\n"
    );
    // RET widens to go to a heading outside it.
    h.keys("RET");
    assert_eq!(
        h.eval("(list (buffer-name) (point) (buffer-narrowed?))"),
        "(\"inbox.org\" 0 #f)"
    );
}

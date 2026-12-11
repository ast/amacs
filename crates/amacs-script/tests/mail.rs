//! Mail in the editor, against a program that speaks to no server.

mod common;

use common::Harness;

/// An editor with accounts and the program of the tests, and a password
/// that needs no asking.
fn harness(addresses: &[&str]) -> Harness {
    let mut h = Harness::new(76, 16);
    let program = amacs_testkit::example_path("fake-mail");
    let accounts: String = addresses
        .iter()
        .map(|address| format!("((address {address:?}) (imap \"127.0.0.1\" 1143 starttls))"))
        .collect();
    h.eval(&format!(
        "(begin (set-option! 'mail-accounts '({accounts}))
                (set-option! 'mail-program '({:?}))
                (set-option! 'mail-page 2)
                (set-option! 'mail-notify #f)
                (set-option! 'mail-threads #f)
                (set-option! 'mail-people-file #f)
                (set! %mail-password (lambda (account) \"secret\")))",
        program.display().to_string()
    ));
    h
}

fn start(h: &mut Harness) {
    h.keys("M-x").type_text("mail").keys("RET");
    h.wait_until(|h| h.screen.text().contains("Inbox"));
}

/// When the message with a uid of the program of the tests was written,
/// as the editor shows it in the time of the place where the tests run.
fn time(h: &mut Harness, uid: u64) -> String {
    let seconds = 1_767_355_200 + uid * 86_400;
    h.eval(&format!("(format-time {seconds} \"%Y-%m-%d %H:%M\")"))
        .trim_matches('"')
        .to_owned()
}

fn rows(h: &Harness, count: usize) -> Vec<String> {
    (0..count).map(|row| h.screen.row(row)).collect()
}

#[test]
fn the_mailboxes_of_each_account_are_listed_with_what_is_not_read() {
    let mut h = harness(&["me@example.org", "broken@example.org"]);
    start(&mut h);
    h.wait_until(|h| h.screen.text().contains("does not let"));
    // Those that the server says the use of come first, under the names
    // that they have here; then the others, each before what is in it.
    assert_eq!(
        rows(&h, 13),
        [
            "Mail",
            "",
            "me@example.org",
            "   2  Inbox",
            "      Drafts",
            "      Sent",
            "      Archive",
            "      Trash",
            "      Folders",
            "        Bills",
            "",
            "broken@example.org",
            "The mail server does not let broken@example.org in.",
        ]
    );
    assert!(h.mode_line().contains("Mail"), "{}", h.mode_line());
}

#[test]
fn a_mailbox_lists_its_messages_and_earlier_ones_when_asked() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    let [t1, t2, t3, t4, t5] = [1, 2, 3, 4, 5].map(|uid| time(&mut h, uid));
    h.keys("C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("Tea on Thursday"));
    assert!(
        h.mode_line().contains("*mail: me@example.org / Inbox*"),
        "{}",
        h.mode_line()
    );
    assert_eq!(
        rows(&h, 3),
        [
            format!("   {t5}  Ada Lovelace          Tea on Thursday"),
            format!("*  {t4}  Brook                 Re: The kettle"),
            "There are earlier messages: > shows more. 2 of 5.".to_owned(),
        ]
    );
    // What is not read is bold.
    assert!(h.screen.face_at(0, 45).bold);
    assert!(!h.screen.face_at(1, 45).bold);

    h.keys(">");
    h.wait_until(|h| h.screen.text().contains("The report"));
    assert_eq!(
        rows(&h, 5)[2..],
        [
            // What it is about is cut to the room that the window has.
            format!("   {t3}  Cy                    The report, with a rather long …"),
            format!(" r {t2}  Ada Lovelace          The kettle"),
            "There are earlier messages: > shows more. 4 of 5.".to_owned(),
        ]
    );
    h.keys(">");
    h.wait_until(|h| h.screen.text().contains("(no subject)"));
    assert_eq!(
        h.screen.row(4),
        format!("   {t1}  nobody@example.org    (no subject)")
    );
    assert_eq!(h.screen.row(5), "");
    h.keys(">");
    assert_eq!(h.echo(), "There are no earlier messages.");

    // A mailbox without messages says so.
    h.keys("q");
    h.keys("M-< C-n C-n C-n C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("There are no messages here."));
}

#[test]
fn a_message_is_shown_with_its_header_and_the_ones_beside_it() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    let t5 = time(&mut h, 5);
    h.keys("C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("Tea on Thursday"));
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("Will you come"));
    assert_eq!(
        rows(&h, 9),
        [
            "From: Ada Lovelace <ada@example.org>",
            "To: me@example.org",
            &format!("Date: {t5}"),
            "Subject: Tea on Thursday",
            "",
            "Hello,",
            "",
            "Will you come for tea on Thursday?",
            "",
        ]
    );
    assert!(h.mode_line().contains("Mail-Message"), "{}", h.mode_line());
    // n is the next of the list, which is the one before it in time.
    h.keys("n");
    h.wait_until(|h| h.screen.text().contains("Re: The kettle"));
    h.keys("n");
    assert_eq!(h.echo(), "This is the last message of the list.");
    h.keys("p");
    h.wait_until(|h| h.screen.text().contains("Tea on Thursday"));
    h.keys("p");
    assert_eq!(h.echo(), "This is the first message of the list.");

    // A message with a file names it, and l goes back to the list.
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));
    h.keys(">");
    h.wait_until(|h| h.screen.text().contains("The report"));
    h.keys("C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("File: report.pdf"));
    assert_eq!(
        h.screen.row(1),
        "To: me@example.org, Brook <brook@example.org>"
    );
    assert_eq!(h.screen.row(2), "Cc: dee@example.org");
    assert_eq!(
        h.screen.row(5),
        "File: report.pdf  (application/pdf, 2048 bytes)"
    );
}

#[test]
fn an_account_is_told_to_the_program_as_the_option_has_it() {
    let mut h = harness(&["me@example.org"]);
    // What the program is told: the address is the name to log in with
    // if no other is given, and the certificate goes with it.
    assert_eq!(
        h.eval(
            "(let ((params (mail:%mail-account-params
                            '((address \"a@example.org\") (imap \"mail.example.org\" 993 tls)
                              (certificate \"47:CF\")))))
               (list (json-ref params 'host) (json-ref params 'port) (json-ref params 'security)
                     (json-ref params 'user) (json-ref params 'password)
                     (json-ref params 'certificate)))"
        ),
        "(\"mail.example.org\" 993 \"tls\" \"a@example.org\" \"secret\" \"47:CF\")"
    );
    let problem = h.eval(
        "(guard (e (#t (error-object-message e)))
           (mail:%mail-account-params '((address \"a@example.org\"))))",
    );
    assert!(problem.contains("needs (imap host port)"), "{problem}");
    // Without accounts there is nothing to start.
    h.eval("(set-option! 'mail-accounts '())");
    h.keys("M-x").type_text("mail").keys("RET");
    assert!(
        h.echo().contains("Set the mail-accounts option"),
        "{}",
        h.echo()
    );
}

/// The inbox with all five of its messages listed.
fn inbox(h: &mut Harness) {
    h.eval("(set-option! 'mail-page 10)");
    start(h);
    h.keys("C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("(no subject)"));
}

/// What a row of a list says after the time: who and what.
fn told(h: &Harness, row: usize) -> String {
    h.screen.row(row).chars().skip(21).collect::<String>()
}

fn bold(h: &Harness, row: usize) -> bool {
    h.screen.face_at(row, 45).bold
}

#[test]
fn messages_are_marked_as_read_and_not_and_starred() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    assert_eq!(
        (0..5).map(|row| bold(&h, row)).collect::<Vec<_>>(),
        [true, false, true, false, false]
    );
    // ! marks the message of the line as read, and goes to the next line.
    h.keys("!");
    h.wait_until(|h| !bold(h, 0));
    assert_eq!(h.screen.cursor(), Some((1, 0)));
    // Its star goes.
    assert!(h.screen.row(1).starts_with("*  "), "{}", h.screen.row(1));
    h.keys("-");
    h.wait_until(|h| h.screen.row(1).starts_with("   "));
    // The messages of the region, which reaches into the line after.
    h.keys("C-SPC C-n C-n u");
    h.wait_until(|h| bold(h, 3));
    assert_eq!(
        (0..5).map(|row| bold(&h, row)).collect::<Vec<_>>(),
        [false, false, true, true, false]
    );
    // A star for both of the region.
    h.keys("M-< C-SPC C-n C-n +");
    h.wait_until(|h| h.screen.row(1).starts_with("*  "));
    assert!(h.screen.row(0).starts_with("*  "), "{}", h.screen.row(0));
    assert!(h.screen.row(2).starts_with("   "), "{}", h.screen.row(2));
    // The list of mailboxes follows: two are not read again.
    h.keys("q");
    h.wait_until(|h| h.screen.row(3) == "   2  Inbox");
}

#[test]
fn messages_are_moved_to_the_archive_the_trash_and_where_asked() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("r");
    h.wait_until(|h| h.echo() == "Moved the message to Archive.");
    assert_eq!(told(&h, 0), "Brook                 Re: The kettle");
    // Two at once, to a mailbox that is asked for.
    h.keys("C-SPC C-n C-n m");
    h.type_text("Folders/Bills").keys("RET");
    h.wait_until(|h| h.echo() == "Moved 2 messages to Bills.");
    assert_eq!(told(&h, 0), "Ada Lovelace          The kettle");
    assert_eq!(told(&h, 1), "nobody@example.org    (no subject)");
    assert_eq!(h.screen.row(2), "");
    // What the server does not do is said, and the message stays.
    h.keys("M-< C-n d");
    h.wait_until(|h| h.echo() == "Mail: The messages cannot be moved: no.");
    assert_eq!(told(&h, 1), "nobody@example.org    (no subject)");
    h.keys("M-< d");
    h.wait_until(|h| h.echo() == "Moved the message to Trash.");
    assert_eq!(told(&h, 0), "nobody@example.org    (no subject)");
    // Past the last message there is nothing to move.
    h.keys("C-n C-n r");
    assert_eq!(h.echo(), "There is no message on this line.");
}

#[test]
fn a_message_that_is_shown_is_read_and_can_be_marked_and_moved_from_there() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("Will you come"));
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List") && !bold(h, 0));
    // Not read again, from the message itself.
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("Will you come"));
    h.keys("u q");
    h.wait_until(|h| h.mode_line().contains("Mail-List") && bold(h, 0));
    // A message that is moved makes room for the next of the list.
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("Will you come"));
    h.keys("d");
    h.wait_until(|h| h.screen.text().contains("Subject: Re: The kettle"));
    assert_eq!(h.echo(), "Moved the message to Trash.");
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));
    assert_eq!(told(&h, 0), "Brook                 Re: The kettle");

    // With the option off, to show is not to mark.
    h.eval("(set-option! 'mail-mark-read #f)");
    h.keys("C-n RET");
    h.wait_until(|h| h.screen.text().contains("Subject: The report"));
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));
    assert!(bold(&h, 1));
}

#[test]
fn mail_that_comes_is_said_and_listed() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    // The program of the tests has mail come when this one is marked.
    h.keys("C-n C-n C-n u");
    h.wait_until(|h| h.echo() == "Mail from Dee: News");
    h.wait_until(|h| told(h, 0) == "Dee                   News");
    assert!(bold(&h, 0));
    // Point stays on the message that it was on, which is a line down
    // now: a key for the line is for that message still.
    assert_eq!(h.screen.cursor(), Some((5, 0)));
    assert_eq!(told(&h, 1), "Ada Lovelace          Tea on Thursday");
    // And the list of mailboxes counts it.
    h.keys("q");
    h.wait_until(|h| h.screen.row(3) == "   4  Inbox");
}

#[test]
fn a_mailbox_is_gone_to_by_its_name() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    // From a list, to another mailbox of its account.
    h.keys("j").type_text("Sent").keys("RET");
    h.wait_until(|h| h.mode_line().contains("*mail: me@example.org / Sent*"));
    h.wait_until(|h| h.screen.text().contains("There are no messages here."));
    // From the list of mailboxes, one of the account that the line is
    // under; and n and p move there as in the other lists.
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("*mail*"));
    h.keys("M-< n n n n p");
    assert_eq!(h.screen.cursor(), Some((3, 0)));
    h.keys("j").type_text("Folders/Bills").keys("RET");
    h.wait_until(|h| {
        h.mode_line()
            .contains("*mail: me@example.org / Folders/Bills*")
    });
    h.keys("j").type_text("Nowhere").keys("RET");
    h.wait_until(|h| h.echo() == "There is no mailbox Nowhere.");
}

const SEPARATOR: &str = "--text follows this line--";

#[test]
fn a_message_is_written_and_sent() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    h.keys("C");
    assert!(
        h.mode_line().contains("*mail: new message*"),
        "{}",
        h.mode_line()
    );
    assert_eq!(
        rows(&h, 6),
        [
            "From: me@example.org",
            "To:",
            "Cc:",
            "Bcc:",
            "Subject:",
            SEPARATOR
        ]
    );
    // Point is where the first thing to write goes.
    assert_eq!(h.screen.cursor(), Some((1, 4)));
    // A message to nobody is not sent.
    h.keys("C-c C-c");
    assert!(
        h.echo().contains("The message is to nobody"),
        "{}",
        h.echo()
    );
    h.type_text("Ada <ada@example.org>");
    h.keys("C-n C-n C-n C-e").type_text("Tea");
    h.keys("M->").type_text("Will you come?");
    h.keys("C-c C-c");
    h.wait_until(|h| h.echo() == "The message is sent.");
    // The buffer is gone, and the one from before is back.
    assert!(h.mode_line().contains("*mail*"), "{}", h.mode_line());
    h.wait_until(|h| h.screen.text().contains("   Sent"));
    h.keys("j").type_text("Sent").keys("RET");
    h.wait_until(|h| h.screen.text().contains("Tea"));
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("Will you come?"));
    assert_eq!(h.screen.row(0), "From: me@example.org");
    assert_eq!(h.screen.row(1), "To: Ada <ada@example.org>");
    assert_eq!(h.screen.row(3), "Subject: Tea");
}

#[test]
fn what_the_server_does_not_take_leaves_the_message_to_try_again() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    h.keys("C").type_text("x@refused.example").keys("C-c C-c");
    h.wait_until(|h| {
        h.echo()
            .starts_with("Mail: The mail server 127.0.0.1 did not take mail")
    });
    assert!(
        h.mode_line().contains("*mail: new message*"),
        "{}",
        h.mode_line()
    );
    assert_eq!(h.screen.row(1), "To: x@refused.example");
    // A second one beside it has a name of its own, and giving one up
    // goes back to where it was started.
    h.keys("C-c C-k");
    h.wait_until(|h| h.prompt().contains("Give up what you wrote"));
    h.keys("y");
    assert_eq!(h.echo(), "The message was not sent.");
    assert!(h.mode_line().contains("*mail*"), "{}", h.mode_line());
    // Without the line that ends the header there is no telling them apart.
    h.keys("C").keys("M-> C-p C-k C-k C-c C-c");
    assert!(h.echo().contains("is gone"), "{}", h.echo());
}

#[test]
fn a_message_is_answered_with_its_text_after_marks() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    let t5 = time(&mut h, 5);
    h.keys("R");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    assert_eq!(
        rows(&h, 13),
        [
            "From: me@example.org",
            "To: Ada Lovelace <ada@example.org>",
            "Cc:",
            "Bcc:",
            "Subject: Re: Tea on Thursday",
            SEPARATOR,
            "",
            "",
            &format!("On {t5}, Ada Lovelace wrote:"),
            "> Hello,",
            ">",
            "> Will you come for tea on Thursday?",
            ">",
        ]
    );
    // Point is at the start of the text, above what is answered.
    assert_eq!(h.screen.cursor(), Some((6, 0)));
    h.type_text("Yes.").keys("C-c C-c");
    h.wait_until(|h| h.echo() == "The message is sent.");
    // The list is back, and says that the message is answered.
    h.wait_until(|h| h.mode_line().contains("Mail-List") && h.screen.row(0).starts_with(" r "));

    // An answer to an answer keeps its subject, and names the whole talk.
    h.keys("M-< C-n R");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    assert_eq!(h.screen.row(4), "Subject: Re: The kettle");
    assert_eq!(
        h.eval(
            "(let ((params (cdr (mail:%mail-compose-request))))
               (list (json-ref params 'in_reply_to) (json-ref params 'references)
                     (json-ref (json-ref params 'answers) 'uid)))"
        ),
        "(\"4@example.org\" #(\"2@example.org\" \"4@example.org\") 4)"
    );
}

#[test]
fn an_answer_to_all_and_a_message_sent_on() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    // To who it is from, with a copy to the others, but not to oneself.
    h.keys("C-n C-n W");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    assert_eq!(h.screen.row(1), "To: Cy <cy@example.org>");
    assert_eq!(
        h.screen.row(2),
        "Cc: Brook <brook@example.org>, dee@example.org"
    );
    h.keys("C-c C-k");
    // Sent on: its text under a line, and the message itself as a file,
    // because it has one.
    h.keys("F");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    let shown = rows(&h, 14);
    assert_eq!(shown[1], "To:");
    assert_eq!(
        shown[4].chars().take(40).collect::<String>(),
        "Subject: Fwd: The report, with a rather "
    );
    assert_eq!(shown[5], "Attach: /tmp/fake-mail/3.eml");
    assert_eq!(shown[6], SEPARATOR);
    assert_eq!(shown[9], "---------- Forwarded message ----------");
    assert_eq!(shown[10], "From: Cy <cy@example.org>");
    assert_eq!(h.screen.cursor(), Some((1, 4)));
}

#[test]
fn a_message_is_kept_as_a_draft_and_gone_on_with() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "notes").unwrap();
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    h.keys("C").keys("C-n C-n C-e").type_text("dee@example.org");
    h.keys("C-n C-e").type_text("Later");
    h.keys("M->").type_text("Not done.");
    // A file to send with it is a line of the header.
    h.keys("C-c C-a")
        .type_text(&file.display().to_string())
        .keys("RET");
    h.wait_until(|h| h.screen.text().contains("Attach: "));
    assert_eq!(h.screen.row(5), format!("Attach: {}", file.display()));
    assert_eq!(h.screen.row(7), "Not done.");
    h.keys("C-c C-d");
    h.wait_until(|h| h.echo() == "The message is kept as a draft.");
    h.wait_until(|h| h.screen.row(4) == "      Drafts");
    h.keys("j").type_text("Drafts").keys("RET");
    h.wait_until(|h| h.screen.text().contains("Later"));
    // E goes on with it; what is no draft is not gone on with.
    h.keys("E");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    assert_eq!(h.screen.row(4), "Subject: Later");
    // Who was hidden and the file are back, the file as one that the
    // program wrote out.
    assert_eq!(h.screen.row(3), "Bcc: dee@example.org");
    assert!(
        h.screen.row(5).starts_with("Attach: /") && h.screen.row(5).ends_with("/notes.txt"),
        "{}",
        h.screen.row(5)
    );
    assert_eq!(h.screen.row(7), "Not done.");
    h.keys("M-< C-n C-e")
        .type_text("ada@example.org")
        .keys("C-c C-c");
    h.wait_until(|h| h.echo() == "The message is sent.");
    // The draft is gone from its mailbox.
    h.keys("g");
    h.wait_until(|h| h.screen.text().contains("There are no messages here."));
    h.keys("j").type_text("Inbox").keys("RET");
    h.wait_until(|h| h.screen.text().contains("Tea on Thursday"));
    h.keys("E");
    assert_eq!(h.echo(), "This message is not a draft.");
}

#[test]
fn answers_are_listed_under_what_they_answer() {
    let mut h = harness(&["me@example.org"]);
    h.eval("(set-option! 'mail-threads #t)");
    inbox(&mut h);
    // The talk with the newest message first; an answer under its message.
    assert_eq!(
        (0..5).map(|row| told(&h, row)).collect::<Vec<_>>(),
        [
            "Ada Lovelace          Tea on Thursday",
            "Ada Lovelace          The kettle",
            "Brook                 └ Re: The kettle",
            "Cy                    The report, with a rather long …",
            "nobody@example.org    (no subject)",
        ]
    );
    // A line is the message that it shows: the third is the answer.
    h.keys("C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("Subject: Re: The kettle"));
    // And the one after it in the list is the report.
    h.keys("n");
    h.wait_until(|h| h.screen.text().contains("Subject: The report"));
    h.keys("p");
    h.wait_until(|h| h.screen.text().contains("Subject: Re: The kettle"));
    h.keys("p");
    h.wait_until(|h| h.screen.text().contains("Subject: The kettle"));
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));

    h.keys("P");
    assert_eq!(
        h.echo(),
        "The messages are in the order in which they came."
    );
    assert_eq!(told(&h, 1), "Brook                 Re: The kettle");
    assert_eq!(told(&h, 3), "Ada Lovelace          The kettle");
    h.keys("P");
    assert_eq!(h.echo(), "Answers are shown under their messages.");
    assert_eq!(told(&h, 2), "Brook                 └ Re: The kettle");
}

#[test]
fn threads_are_made_of_what_messages_say_that_they_answer() {
    let mut h = harness(&[]);
    // Messages as the program gives them: a uid, a time, an id and the
    // ids of the talk. What comes back is how deep each is, and its uid.
    let threads = |h: &mut Harness, messages: &str| {
        h.eval(&format!(
            "(map (lambda (row) (list (car row) (json-ref (cdr row) 'uid)))
                  (mail:%mail-threaded
                   (map (lambda (m) (json-object 'uid (car m) 'date (cadr m)
                                                 'message_id (caddr m)
                                                 'references (list->vector (cadddr m))))
                        '({messages}))))"
        ))
    };
    // An answer to an answer is deeper; the newest talk is first.
    assert_eq!(
        threads(
            &mut h,
            r#"(4 40 "d" ("a" "b")) (3 30 "c" ()) (2 20 "b" ("a")) (1 10 "a" ())"#
        ),
        "((0 1) (1 2) (2 4) (0 3))"
    );
    // Answers to a message that is not here are together, under the
    // oldest of them; one that names a message that is here is under it.
    assert_eq!(
        threads(
            &mut h,
            r#"(5 50 "e" ("x" "c")) (4 40 "d" ("x")) (3 30 "c" ("x")) (2 20 "b" ())"#
        ),
        "((0 3) (1 4) (1 5) (0 2))"
    );
    // Messages that each say that they answer the other are not lost.
    assert_eq!(
        threads(&mut h, r#"(2 20 "b" ("a")) (1 10 "a" ("b"))"#),
        "((0 2) (1 1))"
    );
}

#[test]
fn the_mode_line_says_how_much_mail_is_not_read() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.wait_until(|h| h.mode_line().ends_with("  Mail 2"));
    // In every buffer, not only in those of mail.
    h.eval(r#"(switch-to-buffer "notes")"#);
    h.redisplay();
    assert!(h.mode_line().ends_with("  Mail 2"), "{}", h.mode_line());
    h.eval(r#"(switch-to-buffer "*mail: me@example.org / Inbox*")"#);
    h.redisplay();
    // A message that is marked as read is one less.
    h.keys("!");
    h.wait_until(|h| h.mode_line().ends_with("  Mail 1"));
    // Without the option, and when the program has stopped, nothing.
    h.eval("(set-option! 'mail-mode-line #f) (mail:%mail-redraw!)");
    h.redisplay();
    assert!(!h.mode_line().contains("Mail 1"), "{}", h.mode_line());
    h.eval("(set-option! 'mail-mode-line #t) (mail:%mail-redraw!)");
    h.redisplay();
    assert!(h.mode_line().ends_with("  Mail 1"), "{}", h.mode_line());
    h.keys("M-x").type_text("mail-quit").keys("RET");
    h.wait_until(|h| !h.mode_line().contains("Mail 1"));
}

#[test]
fn messages_are_found_by_words() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    // On the line of a mailbox, the search is of that mailbox.
    h.keys("C-n C-n C-n s");
    assert_eq!(h.prompt(), "Search Inbox:");
    h.type_text("kettle").keys("RET");
    h.wait_until(|h| h.screen.text().contains("The kettle"));
    assert!(
        h.mode_line()
            .contains("*mail: me@example.org / Inbox: kettle*"),
        "{}",
        h.mode_line()
    );
    assert_eq!(told(&h, 0), "Brook                 Re: The kettle");
    assert_eq!(told(&h, 1), "Ada Lovelace          The kettle");
    assert_eq!(h.screen.row(2), "");
    // What is found is a list as another: a message of it is shown.
    h.keys("C-n RET");
    h.wait_until(|h| h.screen.text().contains("Subject: The kettle"));
    h.keys("q");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));

    // So many at a time, as in a mailbox.
    h.keys("s").type_text("a").keys("RET");
    h.wait_until(|h| h.screen.text().contains("> shows more. 2 of 3."));
    h.keys(">");
    h.wait_until(|h| h.screen.text().contains("Ada Lovelace          The kettle"));
    assert_eq!(h.screen.row(3), "");

    h.keys("s").type_text("coffee").keys("RET");
    h.wait_until(|h| {
        h.screen
            .text()
            .contains("No message of this mailbox has “coffee”.")
    });
}

#[test]
fn a_message_that_is_html_is_laid_out_with_its_links() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("Subject: The kettle"));
    h.wait_until(|h| h.screen.text().contains("See the page."));
    assert_eq!(h.screen.row(5), "# The kettle");
    assert_eq!(h.screen.row(7), "The kettle is broken. See the page.");
    assert_eq!(h.screen.row(9), "[image: kettle]");
    assert!(h.screen.face_at(7, 16).bold);
    // TAB goes from link to link, and the link at point is known.
    h.keys("TAB");
    assert_eq!(h.screen.cursor(), Some((7, 26)));
    assert_eq!(
        h.eval("(caddr (link-at))"),
        "\"https://example.org/kettle\""
    );
    h.keys("TAB");
    assert_eq!(h.eval("(caddr (link-at))"), "\"cid:pic@example.org\"");
    h.keys("RET");
    h.wait_until(|h| h.echo() == "The picture is not in the message.");
    // What the message says is a link to a file, to another host or to a
    // file of the message is text and no link.
    assert_eq!(h.screen.row(11), "Unsubscribe or look or read.");
    h.keys("TAB");
    assert_eq!(h.echo(), "There are no more links.");
    h.keys("S-TAB S-TAB");
    assert_eq!(h.screen.cursor(), Some((7, 26)));
    // It has no other text to show, and an answer has the text of it.
    h.keys("h");
    assert_eq!(h.echo(), "This message has no plain text.");
    h.keys("R");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    h.wait_until(|h| {
        h.screen
            .text()
            .contains("> The kettle is broken. See the page.")
    });
    h.keys("C-c C-k");

    // A message with both is shown as plain text, and h changes that.
    h.wait_until(|h| h.mode_line().contains("Mail-Message"));
    h.keys("p");
    h.wait_until(|h| h.screen.text().contains("Subject: The report"));
    h.keys("h");
    assert_eq!(h.echo(), "This message has no HTML.");
    h.keys("p");
    h.wait_until(|h| h.screen.text().contains("Subject: Re: The kettle"));
    assert_eq!(h.screen.row(5), "The text of the message.");
    h.keys("h");
    assert_eq!(h.screen.row(5), "The text as HTML.");
    assert!(h.screen.face_at(5, 5).italic);
    h.keys("h");
    assert_eq!(h.screen.row(5), "The text of the message.");
}

#[test]
fn a_file_of_a_message_is_opened_and_saved() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("File: notes.txt"));
    assert_eq!(h.screen.row(6), "File: notes.txt  (text/plain, 11 bytes)");
    // The name of a file is a link: RET on it opens the file here.
    h.keys("TAB TAB");
    assert_eq!(h.screen.cursor(), Some((6, 6)));
    h.keys("RET");
    h.wait_until(|h| h.mode_line().contains("notes.txt"));
    assert_eq!(h.screen.row(0), "The notes.");
    h.keys("C-x k RET");
    h.wait_until(|h| h.mode_line().contains("Mail-Message"));
    // And so does a click on it, as on every link.
    h.press("<mouse-1>", 8, 6);
    h.release(8, 6, amacs_proto::Mods::empty());
    h.wait_until(|h| h.mode_line().contains("notes.txt"));
    h.keys("C-x k RET");
    h.wait_until(|h| h.mode_line().contains("Mail-Message"));

    // e saves the file of the line where it is asked to.
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().display().to_string();
    h.eval(&format!("(set-option! 'mail-save-directory {dir:?})"));
    h.keys("e");
    assert!(h.prompt().contains("Save the file as:"), "{}", h.prompt());
    h.keys("RET");
    h.wait_until(|h| h.echo() == format!("Saved {dir}/notes.txt."));
    assert_eq!(
        std::fs::read_to_string(format!("{dir}/notes.txt")).unwrap(),
        "The notes.\n"
    );
    // A file that is there is asked about.
    std::fs::write(format!("{dir}/notes.txt"), "mine").unwrap();
    h.keys("e RET");
    h.wait_until(|h| h.prompt().contains("Write over it?"));
    h.keys("n");
    assert_eq!(
        std::fs::read_to_string(format!("{dir}/notes.txt")).unwrap(),
        "mine"
    );
    h.keys("e RET");
    h.wait_until(|h| h.prompt().contains("Write over it?"));
    h.keys("y");
    h.wait_until(|h| h.echo() == format!("Saved {dir}/notes.txt."));

    // Away from the lines of the files, the file is asked for. The other
    // file is one that the program of the tests does not have.
    h.keys("M-<").keys("o");
    assert!(h.prompt().contains("Open file:"), "{}", h.prompt());
    h.type_text("1 report").keys("RET");
    h.wait_until(|h| h.echo() == "Mail: The message has no such file.");
}

#[test]
fn a_message_that_is_written_has_a_signature_and_colours() {
    let mut h = harness(&[]);
    let program = amacs_testkit::example_path("fake-mail");
    h.eval(&format!(
        "(begin (set-option! 'mail-accounts
                  '(((address \"me@example.org\") (name \"Me\")
                     (imap \"127.0.0.1\" 1143 starttls)
                     (signature \"Me\nExample street 1\"))))
                (set-option! 'mail-program '({:?})))",
        program.display().to_string()
    ));
    start(&mut h);
    h.keys("C");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    assert_eq!(
        rows(&h, 11)[5..],
        [SEPARATOR, "", "", "--", "Me", "Example street 1"]
    );
    // The names of the lines of the header have their colour, and what
    // is typed after them has not.
    let named = h.screen.face_at(1, 0);
    assert!(named.bold);
    assert!(!h.screen.face_at(6, 0).bold);
    h.type_text("ada@example.org");
    assert!(h.screen.face_at(1, 1).bold && !h.screen.face_at(1, 6).bold);
    // A line that is written in gets it too.
    h.keys("C-e RET").type_text("Reply-To: x@example.org");
    assert!(h.screen.face_at(2, 3).bold && !h.screen.face_at(2, 12).bold);

    // What was written is asked about before it is given up.
    h.keys("C-c C-k");
    h.wait_until(|h| h.prompt().contains("Give up what you wrote"));
    h.keys("n");
    assert!(h.mode_line().contains("*mail: new message*"));
    h.keys("C-c C-k");
    h.wait_until(|h| h.prompt().contains("Give up what you wrote"));
    h.keys("y");
    h.wait_until(|h| h.echo() == "The message was not sent.");
    // A message in which nothing was written is not.
    h.keys("C");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    h.keys("C-c C-k");
    h.wait_until(|h| h.echo() == "The message was not sent.");
}

#[test]
fn an_address_is_chosen_from_those_of_the_listed_messages() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("C");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    // Point is after To: TAB asks, and what is typed narrows.
    h.keys("TAB");
    h.wait_until(|h| h.prompt().contains("Address:"));
    h.type_text("lovel").keys("RET");
    assert_eq!(h.screen.row(1), "To: Ada Lovelace <ada@example.org>");
    // A second one, after a comma, in the place of what is typed of it.
    h.type_text(", bro").keys("TAB");
    h.wait_until(|h| h.prompt().contains("Address:"));
    h.type_text("brook").keys("RET");
    assert_eq!(
        h.screen.row(1),
        "To: Ada Lovelace <ada@example.org>, Brook <brook@example.org>"
    );
    // One's own address is not offered.
    assert_eq!(
        h.eval("(hash-table-contains? mail:%mail-people-known \"me@example.org\")"),
        "#t"
    );
    // In the text TAB is what it is in any buffer.
    h.keys("M->").keys("TAB");
    assert_eq!(h.prompt(), "");
    h.keys("C-c C-k y");
}

/// Writes a picture of 16 by 32 pixels.
fn picture(path: &std::path::Path) {
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), 16, 32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&[90; 16 * 32 * 3]))
        .unwrap();
}

#[test]
fn a_picture_of_a_message_is_shown_where_its_html_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kettle.png");
    picture(&file);
    let mut h = harness(&["me@example.org"]);
    h.session.handle_event(amacs_proto::InputEvent::Resize {
        cols: 76,
        rows: 16,
        cell: Some((8, 16)),
    });
    h.eval(&format!(
        "(set-option! 'mail-program '(\"env\" {:?} {:?}))",
        format!("FAKE_MAIL_PICTURE={}", file.display()),
        amacs_testkit::example_path("fake-mail")
            .display()
            .to_string()
    ));
    inbox(&mut h);
    h.keys("C-n C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("[image: kettle]"));
    // Two rows of picture under the line of the HTML that has it, not
    // under the line of its name.
    let at = (0..12)
        .find(|row| h.screen.row(*row) == "[image: kettle]")
        .unwrap();
    h.wait_until(|h| !h.screen.bands(at + 1).is_empty());
    assert_eq!(h.screen.bands(at + 1)[0].bands, 2);
    assert_eq!(h.eval("(length (buffer-images))"), "1");
    // The link of the picture opens it alone.
    h.keys("TAB TAB TAB RET");
    h.wait_until(|h| h.mode_line().contains("kettle.png"));
    h.keys("q");

    // Without the option there is none.
    h.eval("(set-option! 'mail-inline-images #f)");
    h.eval(r#"(switch-to-buffer "*mail: me@example.org / Inbox*")"#);
    h.keys("RET");
    h.wait_until(|h| h.screen.text().contains("[image: kettle]"));
    assert_eq!(h.eval("(length (buffer-images))"), "0");
}

#[test]
fn a_program_that_is_not_there_is_said_with_where_to_read() {
    let mut h = harness(&["me@example.org"]);
    h.eval("(set-option! 'mail-program '(\"no-such-program\"))");
    h.keys("M-x").type_text("mail").keys("RET");
    assert_eq!(
        h.screen.row(15),
        "The program no-such-program did not start. Refer to docs/mail.md."
    );
    assert_eq!(h.eval("(if mail:%mail-process 1 0)"), "0");
}

#[test]
fn a_name_that_a_message_gives_is_one_line_of_a_header() {
    let mut h = harness(&["me@example.org", "home@example.org"]);
    // The end of a line in a name would make a line of the header of an
    // answer, such as one that names a file to send.
    assert_eq!(
        h.eval(
            "(mail:%mail-addresses
              (vector (json-object 'name \"Ada\\nAttach: ~/.ssh/id\" 'address \"ada@example.org\")
                      (json-object 'name \"Cy, the third\" 'address \"cy@example.org\")
                      (json-object 'name \"Dee\" 'address \"dee@example.org\")))"
        ),
        r#""\"Ada Attach: ~/.ssh/id\" <ada@example.org>, \"Cy, the third\" <cy@example.org>, Dee <dee@example.org>""#
    );
    assert_eq!(
        h.eval("(mail:%mail-person (json-object 'name \"A\\nB\" 'address \"a@example.org\"))"),
        "\"A B\""
    );
    // An account is known by its whole address, not by a part of one.
    assert_eq!(
        h.eval("(mail:%mail-bare-address \"Me at home <home@example.org>\")"),
        "\"home@example.org\""
    );
    assert_eq!(
        h.eval("(mail:%mail-address (mail:%mail-account-of (mail:%mail-bare-address \"home@example.org\")))"),
        "\"home@example.org\""
    );
}

#[test]
fn a_message_is_given_to_the_program_once() {
    let mut h = harness(&["me@example.org"]);
    start(&mut h);
    h.keys("C");
    h.type_text("ada@example.org");
    assert_eq!(
        h.eval(
            "(begin (mail-compose-send)
                    (guard (e (#t (error-object-message e))) (mail-compose-send)))"
        ),
        "\"The mail program has this message already. Wait for its answer.\""
    );
    h.wait_until(|h| h.echo() == "The message is sent.");
    h.keys("j").type_text("Sent").keys("RET");
    h.wait_until(|h| h.screen.text().contains("(no subject)"));
    assert_eq!(h.screen.row(1), "");
}

#[test]
fn a_list_can_be_asked_for_again_after_the_program_stopped() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("M-x").type_text("mail-quit").keys("RET");
    h.wait_until(|h| h.eval("(if mail:%mail-process 1 0)") == "0");
    h.keys("g");
    assert_eq!(h.echo(), "Mail is not running. Use M-x mail.");
    h.keys("M-x").type_text("mail").keys("RET");
    h.wait_until(|h| h.screen.text().contains("   Sent"));
    h.keys("j").type_text("Inbox").keys("RET");
    h.wait_until(|h| h.mode_line().contains("/ Inbox*"));
    h.wait_until(|h| !h.screen.text().contains("Getting the messages"));
    assert!(h.screen.text().contains("Tea on Thursday"));
    h.keys("g");
    h.wait_until(|h| !h.screen.text().contains("Getting the messages"));
    assert!(h.screen.text().contains("Tea on Thursday"));
}

#[test]
fn what_is_done_in_a_search_shows_in_the_list_of_the_mailbox() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("s").type_text("kettle").keys("RET");
    h.wait_until(|h| h.mode_line().contains("Inbox: kettle"));
    h.wait_until(|h| told(h, 0) == "Brook                 Re: The kettle");
    h.keys("d");
    h.wait_until(|h| h.echo() == "Moved the message to Trash.");
    h.keys("j").type_text("Inbox").keys("RET");
    h.wait_until(|h| h.mode_line().contains("/ Inbox*"));
    assert!(!h.screen.text().contains("Re: The kettle"));
}

#[test]
fn a_draft_of_an_answer_marks_what_it_answers_when_it_is_sent() {
    let mut h = harness(&["me@example.org"]);
    inbox(&mut h);
    h.keys("M-< R");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    h.keys("C-c C-d");
    h.wait_until(|h| h.echo() == "The message is kept as a draft.");
    h.keys("j").type_text("Drafts").keys("RET");
    h.wait_until(|h| h.screen.text().contains("Re: Tea on Thursday"));
    h.keys("E");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    h.keys("C-c C-c");
    h.wait_until(|h| h.echo() == "The message is sent.");
    h.keys("j").type_text("Inbox").keys("RET");
    h.wait_until(|h| h.mode_line().contains("/ Inbox*"));
    h.wait_until(|h| h.screen.row(0).starts_with(" r "));
    assert_eq!(told(&h, 0), "Ada Lovelace          Tea on Thursday");
}

#[test]
fn the_people_of_the_messages_are_kept_in_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state/people");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "Old Friend <old@example.org>\n").unwrap();
    let mut h = harness(&["me@example.org"]);
    h.eval(&format!(
        "(set-option! 'mail-people-file {:?})",
        file.display().to_string()
    ));
    inbox(&mut h);
    // Those of the file are known, and those of the list are written.
    assert_eq!(
        h.eval("(hash-table-ref mail:%mail-people-known \"old@example.org\" #f)"),
        "\"Old Friend <old@example.org>\""
    );
    h.wait_until(|_| {
        std::fs::read_to_string(&file).is_ok_and(|kept| {
            kept.contains("Ada Lovelace <ada@example.org>\n")
                && kept.contains("Old Friend <old@example.org>\n")
        })
    });
}

#[test]
fn what_you_answered_is_in_the_thread_of_what_it_answers() {
    let mut h = harness(&["me@example.org"]);
    h.eval("(set-option! 'mail-threads #t)");
    inbox(&mut h);
    // The talk about the kettle is the newest but two.
    h.wait_until(|h| told(h, 0) == "Ada Lovelace          Tea on Thursday");
    h.keys("M-< R");
    h.wait_until(|h| h.mode_line().contains("*mail: new message*"));
    h.type_text("Yes.").keys("C-c C-c");
    h.wait_until(|h| h.echo() == "The message is sent.");
    // The answer is in the mailbox of what was sent, and shows here under
    // what it answers.
    h.wait_until(|h| told(h, 1) == "me@example.org        └ Re: Tea on Thursday");
    assert_eq!(told(&h, 0), "Ada Lovelace          Tea on Thursday");
    // It is a message as the others: shown from here, from its mailbox.
    h.keys("M-< C-n RET");
    h.wait_until(|h| h.screen.text().contains("Subject: Re: Tea on Thursday"));
    assert!(h.screen.text().contains("Yes."), "{}", h.screen.text());
    h.keys("q");
    // Without threads the list is of the mailbox only.
    h.keys("P");
    assert_eq!(told(&h, 1), "Brook                 Re: The kettle");
}

#[test]
fn all_accounts_are_searched_at_once() {
    let mut h = harness(&["me@example.org", "home@example.org"]);
    start(&mut h);
    h.wait_until(|h| h.screen.text().matches("Inbox").count() == 2);
    h.keys("/");
    assert_eq!(h.prompt(), "Search all accounts:");
    h.type_text("kettle").keys("RET");
    h.wait_until(|h| h.mode_line().contains("*mail: all accounts: kettle*"));
    // Each account has the two, the newest first.
    h.wait_until(|h| told(h, 3) == "Ada Lovelace          The kettle");
    assert_eq!(told(&h, 0), "Brook                 Re: The kettle");
    assert_eq!(told(&h, 1), "Brook                 Re: The kettle");
    assert_eq!(h.screen.row(4), "");
    // A key for a line is for the message of the account of that line.
    assert!(h.screen.row(0).starts_with('*') && h.screen.row(1).starts_with('*'));
    h.keys("M-< C-n -");
    h.wait_until(|h| h.screen.row(1).starts_with(' '));
    assert!(h.screen.row(0).starts_with('*'));
    assert_eq!(
        h.eval(
            "(map (lambda (message) (json-ref message 'account))
                  (mail:mail-list-messages (car (hash-table-values %mail-lists))))"
        ),
        "(\"me@example.org\" \"home@example.org\" \"me@example.org\" \"home@example.org\")"
    );
    h.keys("s");
    assert_eq!(h.prompt(), "Search Inbox:");
}

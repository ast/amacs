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
        rows(&h, 10),
        [
            "Mail",
            "",
            "me@example.org",
            "   2  Inbox",
            "      Sent",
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
            "There are earlier messages: m shows more. 2 of 5.".to_owned(),
        ]
    );
    // What is not read is bold.
    assert!(h.screen.face_at(0, 45).bold);
    assert!(!h.screen.face_at(1, 45).bold);

    h.keys("m");
    h.wait_until(|h| h.screen.text().contains("The report"));
    assert_eq!(
        rows(&h, 5)[2..],
        [
            // What it is about is cut to the room that the window has.
            format!("   {t3}  Cy                    The report, with a rather long …"),
            format!(" r {t2}  Ada Lovelace          The kettle"),
            "There are earlier messages: m shows more. 4 of 5.".to_owned(),
        ]
    );
    h.keys("m");
    h.wait_until(|h| h.screen.text().contains("(no subject)"));
    assert_eq!(
        h.screen.row(4),
        format!("   {t1}  nobody@example.org    (no subject)")
    );
    assert_eq!(h.screen.row(5), "");
    h.keys("m");
    assert_eq!(h.echo(), "There are no earlier messages.");

    // A mailbox without messages says so.
    h.keys("l");
    h.keys("M-< C-n C-n C-n C-n RET");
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
    h.keys("l");
    h.wait_until(|h| h.mode_line().contains("Mail-List"));
    h.keys("m");
    h.wait_until(|h| h.screen.text().contains("The report"));
    h.keys("C-n C-n RET");
    h.wait_until(|h| h.screen.text().contains("File: report.pdf"));
    assert_eq!(
        h.screen.row(4),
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

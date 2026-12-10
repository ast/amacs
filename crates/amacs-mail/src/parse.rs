//! Messages as they are sent, read for the editor: who, when, about what,
//! and the text. The reading itself is the `mail-parser` crate's, which
//! knows the encodings and charsets that mail has gathered.

use mail_parser::{AddressList, MessageParser, MessageRef};

use crate::protocol::{Attachment, Message, Person, Summary};

/// The flags of a message that the editor shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
}

fn people(list: Option<AddressList<'_>>) -> Vec<Person> {
    list.map(|list| {
        list.mailboxes()
            .filter_map(|mailbox| {
                Some(Person {
                    name: mailbox
                        .name()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(ToOwned::to_owned),
                    address: mailbox.address()?.to_owned(),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// One line of a header's text: a subject may be folded over lines, and
/// have tabs in it.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn summary_of(
    message: &MessageRef<'_>,
    uid: u32,
    size: u32,
    flags: Flags,
    received: i64,
) -> Summary {
    // The talk that it is in, the first message first; what it answers is
    // the last of that, if the header that lists them all does not say so.
    let mut references: Vec<String> = message
        .references()
        .map(|list| list.iter().map(ToOwned::to_owned).collect())
        .unwrap_or_default();
    if let Some(answered) = message.in_reply_to().and_then(|list| list.last())
        && references.last().map(String::as_str) != Some(answered)
    {
        references.push(answered.to_owned());
    }
    Summary {
        uid,
        subject: message.subject().map(one_line).unwrap_or_default(),
        from: people(message.from()),
        to: people(message.to()),
        cc: people(message.cc()),
        date: message
            .date()
            .filter(mail_parser::DateTime::is_valid)
            .map_or(received, |date| date.to_timestamp()),
        size,
        seen: flags.seen,
        flagged: flags.flagged,
        answered: flags.answered,
        draft: flags.draft,
        reply_to: people(message.reply_to()),
        message_id: message.message_id().map(ToOwned::to_owned),
        references,
    }
}

/// What the header of a message says, for a list. `received` is when the
/// server got the message, in seconds since 1970, for a message that does
/// not say when it was written. A header that cannot be read at all gives
/// a summary with nothing but the numbers.
pub fn summary(header: &[u8], uid: u32, size: u32, flags: Flags, received: i64) -> Summary {
    match MessageParser::default().parse_headers(header) {
        Some(message) => summary_of(&message.root(), uid, size, flags, received),
        None => Summary {
            uid,
            subject: String::new(),
            from: Vec::new(),
            to: Vec::new(),
            cc: Vec::new(),
            date: received,
            size,
            seen: flags.seen,
            flagged: flags.flagged,
            answered: flags.answered,
            draft: flags.draft,
            reply_to: Vec::new(),
            message_id: None,
            references: Vec::new(),
        },
    }
}

/// A whole message: its summary, its text and the files that came with it.
/// `None` for bytes that are no message.
pub fn message(raw: &[u8], uid: u32, flags: Flags, received: i64) -> Option<Message> {
    let parsed = MessageParser::default().parse(raw)?;
    let root = parsed.root();
    let size = u32::try_from(raw.len()).unwrap_or(u32::MAX);
    let text = root
        .text_bodies()
        .map(|part| part.trim_end().replace("\r\n", "\n"))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let html = root
        .html_body()
        .any(|part| part.is_content_type("text", "html"));
    let attachments = root
        .attachments()
        .map(|part| {
            let kind = part.content_type().map_or_else(
                || "application/octet-stream".to_owned(),
                |kind| match kind.subtype() {
                    Some(subtype) => format!("{}/{subtype}", kind.ctype()).to_ascii_lowercase(),
                    None => kind.ctype().to_ascii_lowercase(),
                },
            );
            Attachment {
                name: part
                    .attachment_name()
                    .map(one_line)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "(no name)".to_owned()),
                kind,
                size: part.decoded_len(),
            }
        })
        .collect();
    Some(Message {
        summary: summary_of(&root, uid, size, flags, received),
        text,
        html,
        attachments,
        file: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = "From: Ada Lovelace <ada@example.org>\r\n\
        To: brook@example.org, \"Cy, the third\" <cy@example.org>\r\n\
        Subject: =?UTF-8?Q?Te_p=C3=A5_torsdag?=\r\n \tand more\r\n\
        Date: Thu, 10 Dec 2026 09:30:00 +0100\r\n\
        Message-ID: <3@example.org>\r\n\
        References: <1@example.org> <2@example.org>\r\n\
        In-Reply-To: <2@example.org>\r\n\
        Content-Type: text/plain; charset=iso-8859-1\r\n\
        Content-Transfer-Encoding: quoted-printable\r\n\
        \r\n\
        Hej,\r\n\
        kommer du p=E5 torsdag?\r\n";

    #[test]
    fn a_header_says_who_when_and_about_what() {
        let header = PLAIN.split("\r\n\r\n").next().unwrap();
        let flags = Flags {
            seen: true,
            ..Flags::default()
        };
        let summary = summary(header.as_bytes(), 30, 412, flags, 5);
        assert_eq!(summary.subject, "Te på torsdag and more");
        assert_eq!(
            summary.from,
            [Person {
                name: Some("Ada Lovelace".to_owned()),
                address: "ada@example.org".to_owned()
            }]
        );
        assert_eq!(summary.to.len(), 2);
        assert_eq!(summary.to[0].name, None);
        assert_eq!(summary.to[1].name.as_deref(), Some("Cy, the third"));
        // 09:30 at one hour east of Greenwich.
        assert_eq!(summary.date, 1_796_891_400);
        assert_eq!(summary.message_id.as_deref(), Some("3@example.org"));
        assert_eq!(summary.references, ["1@example.org", "2@example.org"]);
        assert!(summary.seen && !summary.flagged);
        assert_eq!((summary.uid, summary.size), (30, 412));
    }

    #[test]
    fn a_message_without_a_date_has_the_time_that_the_server_got_it() {
        let summary = summary(
            b"Subject: x\r\nIn-Reply-To: <9@x>\r\n",
            1,
            2,
            Flags::default(),
            77,
        );
        assert_eq!(summary.date, 77);
        assert_eq!(summary.references, ["9@x"]);
        assert_eq!(summary.subject, "x");
    }

    #[test]
    fn the_text_of_a_message_is_decoded() {
        let message = message(PLAIN.as_bytes(), 30, Flags::default(), 0).unwrap();
        assert_eq!(message.text, "Hej,\nkommer du på torsdag?");
        assert!(!message.html);
        assert!(message.attachments.is_empty());
    }

    #[test]
    fn a_message_of_parts_has_its_text_and_its_files() {
        let raw = "From: a@example.org\r\n\
            Subject: Report\r\n\
            MIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"outer\"\r\n\
            \r\n\
            --outer\r\n\
            Content-Type: multipart/alternative; boundary=\"inner\"\r\n\
            \r\n\
            --inner\r\n\
            Content-Type: text/plain; charset=utf-8\r\n\
            \r\n\
            See the file.\r\n\
            --inner\r\n\
            Content-Type: text/html; charset=utf-8\r\n\
            \r\n\
            <p>See the <b>file</b>.</p>\r\n\
            --inner--\r\n\
            --outer\r\n\
            Content-Type: application/pdf; name=\"report.pdf\"\r\n\
            Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
            Content-Transfer-Encoding: base64\r\n\
            \r\n\
            JVBERi0xLjQK\r\n\
            --outer--\r\n";
        let message = message(raw.as_bytes(), 1, Flags::default(), 0).unwrap();
        assert_eq!(message.text, "See the file.");
        assert!(message.html);
        assert_eq!(
            message.attachments,
            [Attachment {
                name: "report.pdf".to_owned(),
                kind: "application/pdf".to_owned(),
                size: 9
            }]
        );
    }

    #[test]
    fn a_message_that_is_html_only_has_the_text_of_that() {
        let raw = "Subject: x\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
            <html><body><p>One &amp; two</p></body></html>\r\n";
        let message = message(raw.as_bytes(), 1, Flags::default(), 0).unwrap();
        assert!(message.html);
        assert!(message.text.contains("One & two"), "{:?}", message.text);
    }
}

//! A message to send, written as the rules of mail say (RFC 5322 and MIME)
//! from what the editor gives: who it is from and to, what it is about,
//! its text and the files that go with it. The writing itself is the
//! `mail-builder` crate's.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address;
use mail_builder::headers::message_id::MessageId;
use mail_builder::headers::raw::Raw;
use mail_parser::MessageParser;

use crate::protocol::{OutgoingParams, Person};

/// The header of a draft that names the message that it answers.
pub const ANSWERS: &str = "X-Amacs-Answers";

/// A message that is ready: its bytes, and what the server that takes it
/// is told beside them.
#[derive(Debug)]
pub struct Outgoing {
    pub raw: Vec<u8>,
    /// The address that it is from.
    pub from: String,
    /// The addresses that it goes to, of To, Cc and Bcc, each once.
    pub recipients: Vec<String>,
    pub message_id: String,
}

/// The people that a line of addresses names, as it is written in a
/// header: `Ada <ada@example.org>, b@example.org`.
pub fn people(line: &str) -> Result<Vec<Person>, String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(Vec::new());
    }
    let header = format!("To: {line}\r\n\r\n");
    let parsed = MessageParser::default().parse_headers(&header);
    let found: Vec<Person> = parsed
        .as_ref()
        .and_then(|message| message.to())
        .map(|list| {
            list.mailboxes()
                .filter_map(|mailbox| {
                    Some(Person {
                        name: mailbox
                            .name()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(ToOwned::to_owned),
                        address: mailbox.address()?.trim().to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let good = |address: &str| {
        let mut parts = address.split('@');
        matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some(local), Some(domain), None)
                if !local.is_empty() && !domain.is_empty()
                    && !address.contains(|c: char| c.is_whitespace() || c == '<' || c == '>')
        )
    };
    if found.is_empty() || found.iter().any(|person| !good(&person.address)) {
        return Err(format!("“{line}” is not a list of addresses."));
    }
    Ok(found)
}

fn address(person: &Person) -> Address<'_> {
    Address::new_address(person.name.as_deref(), person.address.as_str())
}

fn addresses(people: &[Person]) -> Address<'_> {
    Address::new_list(people.iter().map(address).collect())
}

/// What kind of file a name says it is, for those that mail often
/// carries; any other is bytes that the reader's computer knows best.
fn media_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("txt" | "org" | "md" | "log") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("csv") => "text/csv",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("zip") => "application/zip",
        Some("json") => "application/json",
        Some("ics") => "text/calendar",
        Some("eml") => "message/rfc822",
        _ => "application/octet-stream",
    }
}

static MADE: AtomicU64 = AtomicU64::new(0);

/// An id that no other message has: the time and what tells two of the
/// same instant apart, at the domain of the address that the message is
/// from. The name of this computer is not in it.
fn new_message_id(from: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let count = MADE.fetch_add(1, Ordering::Relaxed);
    let domain = from.rsplit('@').next().unwrap_or("localhost");
    format!("{now:x}.{:x}.{count:x}@{domain}", std::process::id())
}

/// Writes the message. A message to send needs someone to send it to; a
/// draft, with `draft`, does not.
pub fn build(params: &OutgoingParams, draft: bool) -> Result<Outgoing, String> {
    let from = people(&params.from)?;
    let [from] = from.as_slice() else {
        return Err("A message is from one address.".to_owned());
    };
    let (to, cc, bcc) = (
        people(&params.to)?,
        people(&params.cc)?,
        people(&params.bcc)?,
    );
    let mut recipients: Vec<String> = Vec::new();
    for person in to.iter().chain(&cc).chain(&bcc) {
        if !recipients
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&person.address))
        {
            recipients.push(person.address.clone());
        }
    }
    if recipients.is_empty() && !draft {
        return Err("The message is to nobody: write an address after To.".to_owned());
    }
    let message_id = new_message_id(&from.address);
    let mut message = MessageBuilder::new()
        .from(address(from))
        .subject(params.subject.trim())
        .message_id(message_id.as_str())
        .text_body(params.text.as_str());
    if !to.is_empty() {
        message = message.to(addresses(&to));
    }
    if !cc.is_empty() {
        message = message.cc(addresses(&cc));
    }
    // Who gets it without the others knowing is told to the server alone,
    // but a draft keeps it, to be sent to them later.
    if draft && !bcc.is_empty() {
        message = message.bcc(addresses(&bcc));
    }
    // The ids are those of messages that came, and are written into the
    // header as they are: one with the end of a line or a space in it
    // would be a line of its own there, and is left out.
    let id = |id: &&String| {
        !id.is_empty()
            && !id
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>'))
    };
    if let Some(answered) = params.in_reply_to.as_ref().filter(id) {
        message = message.in_reply_to(answered.as_str());
    }
    let references: Vec<&str> = params
        .references
        .iter()
        .filter(id)
        .map(String::as_str)
        .collect();
    if !references.is_empty() {
        message = message.references(MessageId::new_list(references.into_iter()));
    }
    // A draft says which message it answers, for when it is sent: the
    // uid and then the mailbox, which is as the server wrote it.
    if draft
        && let Some(answered) = &params.answers
        && !answered.mailbox.contains(|c: char| c.is_control())
    {
        message = message.header(
            ANSWERS,
            Raw::new(format!("{} {}", answered.uid, answered.mailbox)),
        );
    }
    for file in &params.attachments {
        let path = Path::new(file);
        let bytes = std::fs::read(path)
            .map_err(|error| format!("The file {file} cannot be read: {error}."))?;
        let name = path
            .file_name()
            .map_or_else(|| file.clone(), |name| name.to_string_lossy().into_owned());
        message = message.attachment(media_type(path), name, bytes);
    }
    let raw = message
        .write_to_vec()
        .map_err(|error| format!("The message cannot be written: {error}."))?;
    Ok(Outgoing {
        raw,
        from: from.address.clone(),
        recipients,
        message_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> OutgoingParams {
        OutgoingParams {
            account: "me@example.org".to_owned(),
            from: "Åsa Me <me@example.org>".to_owned(),
            to: "Ada Lovelace <ada@example.org>, brook@example.org".to_owned(),
            cc: String::new(),
            bcc: "hidden@example.org, ADA@example.org".to_owned(),
            subject: "Te på torsdag".to_owned(),
            text: "Hej,\n\nkommer du?\n".to_owned(),
            in_reply_to: Some("2@example.org".to_owned()),
            references: vec!["1@example.org".to_owned(), "2@example.org".to_owned()],
            attachments: Vec::new(),
            answers: None,
        }
    }

    #[test]
    fn a_line_of_addresses_names_people() {
        let found = people("Ada Lovelace <ada@example.org>, brook@example.org").unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(
            found[1],
            Person {
                name: None,
                address: "brook@example.org".to_owned()
            }
        );
        assert_eq!(people("  ").unwrap(), []);
        for bad in [
            "ada",
            "ada@",
            "@example.org",
            "Ada <ada>",
            "a b@example.org, ",
        ] {
            assert!(people(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_id_that_would_be_a_line_of_the_header_is_left_out() {
        let mut params = params();
        params.in_reply_to = Some("a@b>\r\nBcc: evil@example.org\r\nX: <c".to_owned());
        params.references = vec![
            "1@example.org".to_owned(),
            "a@b\rBcc: evil@example.org".to_owned(),
            "with space@example.org".to_owned(),
        ];
        let outgoing = build(&params, false).unwrap();
        let text = String::from_utf8(outgoing.raw).unwrap();
        assert!(!text.contains("evil"), "{text}");
        assert!(!text.contains("In-Reply-To"), "{text}");
        assert!(text.contains("References: <1@example.org>\r\n"), "{text}");
    }

    #[test]
    fn a_draft_says_what_it_answers_and_a_sent_message_does_not() {
        let mut params = params();
        params.answers = Some(crate::protocol::Answered {
            mailbox: "Folders/My bills".to_owned(),
            uid: 41,
        });
        let read = |draft| {
            let outgoing = build(&params, draft).unwrap();
            crate::parse::message(&outgoing.raw, 1, crate::parse::Flags::default(), 0).unwrap()
        };
        assert_eq!(read(true).answers, params.answers);
        assert_eq!(read(false).answers, None);
    }

    #[test]
    fn a_message_is_written_as_mail_and_reads_back() {
        let outgoing = build(&params(), false).unwrap();
        assert_eq!(outgoing.from, "me@example.org");
        // Each address once, whatever its case, the hidden one too.
        assert_eq!(
            outgoing.recipients,
            ["ada@example.org", "brook@example.org", "hidden@example.org"]
        );
        let text = String::from_utf8(outgoing.raw.clone()).unwrap();
        assert!(!text.contains("hidden"), "{text}");
        assert!(outgoing.message_id.ends_with("@example.org"));
        let read =
            crate::parse::message(&outgoing.raw, 1, crate::parse::Flags::default(), 0).unwrap();
        assert_eq!(read.summary.subject, "Te på torsdag");
        assert_eq!(read.summary.from[0].name.as_deref(), Some("Åsa Me"));
        assert_eq!(read.summary.to.len(), 2);
        assert_eq!(
            read.summary.message_id.as_deref(),
            Some(outgoing.message_id.as_str())
        );
        assert_eq!(read.summary.references, ["1@example.org", "2@example.org"]);
        assert_eq!(read.text, "Hej,\n\nkommer du?");
        assert!(read.summary.date > 1_700_000_000);
        // Two messages of the same instant have two ids.
        assert_ne!(
            build(&params(), false).unwrap().message_id,
            outgoing.message_id
        );
    }

    #[test]
    fn a_message_needs_someone_to_go_to_and_a_draft_does_not() {
        let mut nobody = params();
        nobody.to = String::new();
        nobody.bcc = String::new();
        assert!(build(&nobody, false).unwrap_err().contains("to nobody"));
        assert!(build(&nobody, true).is_ok());
        // A draft keeps who is hidden.
        let draft = build(&params(), true).unwrap();
        assert!(
            String::from_utf8(draft.raw)
                .unwrap()
                .contains("hidden@example.org")
        );
        let mut two = params();
        two.from = "a@example.org, b@example.org".to_owned();
        assert!(build(&two, false).is_err());
    }

    #[test]
    fn files_go_with_a_message() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.pdf");
        std::fs::write(&file, b"%PDF-1.4\n").unwrap();
        let mut with_file = params();
        with_file.attachments = vec![file.display().to_string()];
        let outgoing = build(&with_file, false).unwrap();
        let read =
            crate::parse::message(&outgoing.raw, 1, crate::parse::Flags::default(), 0).unwrap();
        assert_eq!(read.text, "Hej,\n\nkommer du?");
        assert_eq!(read.attachments.len(), 1);
        assert_eq!(
            (
                read.attachments[0].name.as_str(),
                read.attachments[0].kind.as_str(),
                read.attachments[0].size
            ),
            ("report.pdf", "application/pdf", 9)
        );
        with_file.attachments = vec![dir.path().join("none").display().to_string()];
        assert!(
            build(&with_file, false)
                .unwrap_err()
                .contains("cannot be read")
        );
    }
}

//! What a person writes to find messages, as the keys of the SEARCH
//! command of IMAP (RFC 3501, 6.4.4).
//!
//! Words are looked for in the whole of a message, and all of them must be
//! there. A word after `from:`, `to:`, `cc:`, `subject:` or `body:` is
//! looked for in that part only; `is:unread`, `is:read`, `is:starred` and
//! `is:answered` ask for messages of which that is so. Words between
//! double quotes are looked for as they are, with their spaces.

/// Text as "quoted-printable" writes it (RFC 2045, 6.7), which is how
/// most mail with other letters than those of ASCII is sent.
fn as_sent(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii() && byte != b'=' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("={byte:02X}"));
        }
    }
    out
}

/// One thing that a query asks: a key, and for most the text to find.
fn term(key: Option<&str>, value: &str, literal: bool) -> Result<Option<String>, String> {
    // A string between quotes, in which a quote and a backslash have a
    // backslash before them. What could end the command is left out: the
    // query comes from outside.
    let quoted = |name: &str, value: &str| {
        let mut out = format!("{name} \"");
        for c in value.chars().filter(|c| !c.is_control()) {
            if matches!(c, '"' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    };
    let text = |name: &str| {
        if value.is_ascii() {
            quoted(name, value)
        } else {
            // Some servers, the bridge of Proton among them, look in a
            // message as it was sent and not in what it says. So the
            // text is also looked for as most messages are sent: with
            // the bytes of such letters in hex after an equals sign.
            // The rules of IMAP have only ASCII between quotes. Other
            // letters go as a count of bytes and then the bytes, which a
            // server that has LITERAL+ takes without being asked first.
            let written = if literal {
                let value: String = value.chars().filter(|c| !c.is_control()).collect();
                format!("{name} {{{}+}}\r\n{value}", value.len())
            } else {
                quoted(name, value)
            };
            format!("OR {written} {}", quoted(name, &as_sent(value)))
        }
    };
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(match key {
        None => text("TEXT"),
        Some("from") => text("FROM"),
        Some("to") => text("TO"),
        Some("cc") => text("CC"),
        Some("subject") => text("SUBJECT"),
        Some("body") => text("BODY"),
        Some(_) => match value {
            "unread" => "UNSEEN".to_owned(),
            "read" => "SEEN".to_owned(),
            "starred" => "FLAGGED".to_owned(),
            "answered" => "ANSWERED".to_owned(),
            other => {
                return Err(format!(
                    "After “is:” comes unread, read, starred or answered, not “{other}”."
                ));
            }
        },
    }))
}

/// The words of a query: each with the name before its colon, if that is
/// one that a search knows, and without its quotes.
fn words(query: &str) -> Vec<(Option<&'static str>, String)> {
    const KEYS: [&str; 6] = ["from", "to", "cc", "subject", "body", "is"];
    let mut words = Vec::new();
    let mut key = None;
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in query.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push((key.take(), std::mem::take(&mut word)));
                }
                started = false;
            }
            ':' if !quoted && key.is_none() => {
                match KEYS.iter().find(|key| key.eq_ignore_ascii_case(&word)) {
                    Some(known) => {
                        key = Some(*known);
                        word.clear();
                    }
                    None => word.push(c),
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    // The last word, also with a quote that was not closed.
    if started {
        words.push((key, word));
    }
    words
}

/// The keys of a SEARCH command for a query, or a sentence on why the
/// query asks nothing. With `literal`, text with other letters than those
/// of ASCII is written as a server with LITERAL+ takes it (RFC 7888);
/// without, between quotes, which some servers take and the rules do not
/// have.
pub fn criteria(query: &str, literal: bool) -> Result<String, String> {
    let mut terms = Vec::new();
    for (key, value) in words(query) {
        terms.extend(term(key, &value, literal)?);
    }
    if terms.is_empty() {
        return Err("Write what to search for.".to_owned());
    }
    let keys = terms.join(" ");
    // Letters that are not ASCII need the server to be told how they are
    // written.
    Ok(if keys.is_ascii() {
        keys
    } else {
        format!("CHARSET UTF-8 {keys}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_looked_for_in_the_whole_message() {
        assert_eq!(criteria("tea", false).unwrap(), "TEXT \"tea\"");
        assert_eq!(
            criteria("  tea  thursday ", false).unwrap(),
            "TEXT \"tea\" TEXT \"thursday\""
        );
        assert_eq!(
            criteria("\"tea on thursday\" ada", false).unwrap(),
            "TEXT \"tea on thursday\" TEXT \"ada\""
        );
    }

    #[test]
    fn a_name_before_a_colon_says_where_to_look() {
        assert_eq!(
            criteria("from:ada subject:\"the kettle\" To:me is:unread", false).unwrap(),
            "FROM \"ada\" SUBJECT \"the kettle\" TO \"me\" UNSEEN"
        );
        assert_eq!(criteria("is:starred", false).unwrap(), "FLAGGED");
        // A colon after another word is part of what is looked for.
        assert_eq!(
            criteria("re:tea 10:30", false).unwrap(),
            "TEXT \"re:tea\" TEXT \"10:30\""
        );
        assert_eq!(
            criteria("subject:re:tea", false).unwrap(),
            "SUBJECT \"re:tea\""
        );
        assert!(criteria("is:new", false).unwrap_err().contains("“new”"));
    }

    #[test]
    fn nothing_to_look_for_is_said() {
        assert_eq!(
            criteria("  ", false).unwrap_err(),
            "Write what to search for."
        );
        assert_eq!(
            criteria("from: \"\"", false).unwrap_err(),
            "Write what to search for."
        );
    }

    #[test]
    fn a_query_cannot_end_the_command() {
        assert_eq!(
            criteria("a\\b\r\nx LOGOUT", false).unwrap(),
            "TEXT \"a\\\\b\" TEXT \"x\" TEXT \"LOGOUT\""
        );
        // A quote that is not closed takes the rest.
        assert_eq!(criteria("\"a b", false).unwrap(), "TEXT \"a b\"");
        // Other letters are also looked for as they are sent.
        assert_eq!(
            criteria("på torsdag", false).unwrap(),
            "CHARSET UTF-8 OR TEXT \"på\" TEXT \"p=C3=A5\" TEXT \"torsdag\""
        );
        // To a server that takes bytes without being asked, they go as a
        // count and the bytes, not between quotes.
        assert_eq!(
            criteria("på torsdag", true).unwrap(),
            "CHARSET UTF-8 OR TEXT {3+}\r\npå TEXT \"p=C3=A5\" TEXT \"torsdag\""
        );
        assert_eq!(criteria("tea", true).unwrap(), "TEXT \"tea\"");
        assert_eq!(as_sent("a=ö"), "a=3D=C3=B6");
    }
}

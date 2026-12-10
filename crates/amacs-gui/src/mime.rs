//! The types by which programs hand text and files to each other, through
//! the clipboard, the primary selection and drags.

/// The type of what a drag of files offers: their addresses, one a line.
pub const URI_LIST: &str = "text/uri-list";

/// The types that text is offered as, the one we like best first.
pub const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

/// How many of [`TEXT_TYPES`], from the first, are read: the last two are
/// in an encoding of their own for what is not ASCII, as programs of X
/// know them.
const READ: usize = 3;

/// What password managers add to a copy that programs with a history of
/// the clipboard are not to keep.
pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The type to read text by from what is offered, if text is offered.
pub fn text_type(offered: &[String]) -> Option<&'static str> {
    TEXT_TYPES[..READ]
        .iter()
        .copied()
        .find(|wanted| offered.iter().any(|offer| offer == wanted))
}

/// The type that marks a selection as one that an amacs made. What is
/// read by it is a [`Token`], which says which server made the selection
/// and with which of its requests.
///
/// The type alone does not say that the selection is the editor's own. A
/// program that keeps the clipboard when its owner exits, or a history of
/// it, offers what it has kept under all the types that it found, this
/// one among them: an old kill that is picked from such a history is new
/// to the editor, and so is the kill of another server.
pub const OWN_TYPE: &str = "application/x-amacs-selection";

/// How long a [`Token`] is at most, as text.
pub const TOKEN_MAX: usize = 64;

/// Which request of which server made a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The number that the server made for itself when it started.
    pub server: u64,
    /// The number of its request.
    pub number: u64,
}

impl Token {
    /// The token as it is served for [`OWN_TYPE`].
    pub fn text(self) -> String {
        format!("{:016x}:{}", self.server, self.number)
    }

    /// The token that was read, if it is one.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let (server, number) = text.split_once(':')?;
        let plain = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_alphanumeric());
        (server.len() == 16 && plain(server) && plain(number)).then_some(())?;
        Some(Self {
            server: u64::from_str_radix(server, 16).ok()?,
            number: number.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(types: &[&str]) -> Vec<String> {
        types.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn text_is_read_by_the_best_type_that_is_offered() {
        assert_eq!(
            text_type(&offered(&["STRING", "text/plain", "UTF8_STRING"])),
            Some("text/plain")
        );
        assert_eq!(
            text_type(&offered(&["text/plain;charset=utf-8", SECRET_HINT])),
            Some("text/plain;charset=utf-8"),
            "a copy of a password manager is text like any other"
        );
        assert_eq!(text_type(&offered(&["STRING", "image/png"])), None);
    }

    #[test]
    fn a_token_reads_back_and_what_is_no_token_does_not() {
        let token = Token {
            server: 0x00ab_cdef_0123_4567,
            number: 42,
        };
        assert_eq!(token.text(), "00abcdef01234567:42");
        assert_eq!(Token::parse(token.text().as_bytes()), Some(token));
        let largest = Token {
            server: u64::MAX,
            number: u64::MAX,
        };
        assert!(largest.text().len() <= TOKEN_MAX);
        assert_eq!(Token::parse(largest.text().as_bytes()), Some(largest));
        // What a program that keeps no data of this type hands back, and
        // what is like a token and is none.
        for not in [
            "",
            "secret",
            "00abcdef01234567",
            "00abcdef01234567:",
            "abcdef01234567:42",
            "00abcdef01234567:+42",
            "+0abcdef01234567:42",
            "00abcdef01234567:42\n",
            "00abcdef01234567:99999999999999999999999",
        ] {
            assert_eq!(Token::parse(not.as_bytes()), None, "{not:?}");
        }
        assert_eq!(Token::parse(&[0xff, 0xfe]), None);
    }
}

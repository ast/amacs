//! What a file is, from how it starts.
//!
//! The name of a file says what somebody called it, and whether its start
//! holds a NUL byte says little: a PDF may run for kilobytes in plain
//! ASCII before its first compressed stream. Formats say what they are
//! with a signature in their first bytes, and that is what is looked at
//! here first. One function answers for everything that visits a file.

/// How much of a file is looked at to say what it is: enough for the
/// signature of a tar archive, which is at byte 257, and for a fair
/// sample of the bytes of a file that has no signature.
pub const SNIFFED_BYTES: u64 = 8192;

/// What the start of a file says the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sniffed {
    /// The media type, such as `application/pdf`, if a signature fits.
    pub mime: Option<&'static str>,
    /// Whether the file is text, which a buffer can hold and show.
    pub text: bool,
}

/// A format that can be known by its first bytes.
struct Signature {
    /// Bytes that have to be at places counted from the start. All of
    /// them have to fit.
    parts: &'static [(usize, &'static [u8])],
    mime: &'static str,
    /// Whether the format is text. Such a file is still looked through
    /// for what text does not hold.
    text: bool,
}

impl Signature {
    fn fits(&self, start: &[u8]) -> bool {
        self.parts
            .iter()
            .all(|(at, bytes)| start.get(*at..).is_some_and(|rest| rest.starts_with(bytes)))
    }
}

/// The formats that are known, a more particular one before a more
/// general one. Kept to what is met in a home directory: this says what
/// a file is to a person, it is no copy of file(1).
#[rustfmt::skip]
const SIGNATURES: &[Signature] = &[
    Signature { parts: &[(0, b"%PDF-")], mime: "application/pdf", text: false },
    Signature { parts: &[(0, b"\x89PNG\r\n\x1a\n")], mime: "image/png", text: false },
    Signature { parts: &[(0, b"\xff\xd8\xff")], mime: "image/jpeg", text: false },
    Signature { parts: &[(0, b"GIF87a")], mime: "image/gif", text: false },
    Signature { parts: &[(0, b"GIF89a")], mime: "image/gif", text: false },
    Signature { parts: &[(0, b"RIFF"), (8, b"WEBP")], mime: "image/webp", text: false },
    Signature { parts: &[(0, b"PK\x03\x04")], mime: "application/zip", text: false },
    Signature { parts: &[(0, b"PK\x05\x06")], mime: "application/zip", text: false },
    Signature { parts: &[(0, b"\x1f\x8b")], mime: "application/gzip", text: false },
    Signature { parts: &[(0, b"\xfd7zXZ\x00")], mime: "application/x-xz", text: false },
    Signature { parts: &[(0, b"\x28\xb5\x2f\xfd")], mime: "application/zstd", text: false },
    Signature { parts: &[(0, b"BZh"), (4, b"1AY&SY")], mime: "application/x-bzip2", text: false },
    Signature { parts: &[(257, b"ustar")], mime: "application/x-tar", text: false },
    Signature { parts: &[(0, b"\x7fELF")], mime: "application/x-executable", text: false },
    Signature { parts: &[(0, b"SQLite format 3\x00")], mime: "application/vnd.sqlite3", text: false },
    Signature { parts: &[(0, b"%!PS")], mime: "application/postscript", text: true },
    // What is encrypted says so, where it can: an OpenPGP file that is not
    // written as text has no signature.
    Signature { parts: &[(0, b"age-encryption.org/v1\n")], mime: "application/age", text: false },
    Signature { parts: &[(0, b"-----BEGIN AGE ENCRYPTED FILE-----")], mime: "application/age", text: true },
    Signature { parts: &[(0, b"-----BEGIN PGP MESSAGE-----")], mime: "application/pgp-encrypted", text: true },
    Signature { parts: &[(0, b"<?xml")], mime: "application/xml", text: true },
    Signature { parts: &[(0, b"{\\rtf")], mime: "application/rtf", text: true },
];

/// Says what a file is from its start, which is all that needs to be
/// read of it: at most [`SNIFFED_BYTES`] bytes.
///
/// A signature decides first. Of a file that has none, or whose format is
/// text, a NUL byte says that it is not text, which is what git and grep
/// go by. Bytes that are not UTF-8 do not: text in an older encoding is
/// read all the same, and shown as far as it can be.
pub fn sniff(start: &[u8]) -> Sniffed {
    let signature = SIGNATURES.iter().find(|signature| signature.fits(start));
    Sniffed {
        mime: signature.map(|signature| signature.mime),
        text: signature.is_none_or(|signature| signature.text) && !start.contains(&0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mime(start: &[u8]) -> Option<&'static str> {
        sniff(start).mime
    }

    #[test]
    fn a_pdf_is_known_by_its_signature_though_it_starts_as_text() {
        // As the datasheets that showed this: objects in ASCII, a comment
        // of high bytes, and no NUL or control byte in sight.
        let start =
            b"%PDF-1.7\n%\x80\x80\x80\x80\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n";
        assert_eq!(
            sniff(start),
            Sniffed {
                mime: Some("application/pdf"),
                text: false
            }
        );
    }

    #[test]
    fn formats_are_known_by_their_signatures() {
        let mut tar = vec![b'a'; 512];
        tar[257..262].copy_from_slice(b"ustar");
        let cases: &[(&[u8], &str)] = &[
            (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/png"),
            (b"\xff\xd8\xff\xe0\0\x10JFIF", "image/jpeg"),
            (b"GIF87a\x01\0", "image/gif"),
            (b"GIF89a\x01\0", "image/gif"),
            (b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
            (b"PK\x03\x04\x14\0", "application/zip"),
            (b"PK\x05\x06\0\0", "application/zip"),
            (b"\x1f\x8b\x08\0", "application/gzip"),
            (b"\xfd7zXZ\0\0\x04", "application/x-xz"),
            (b"\x28\xb5\x2f\xfd\x24", "application/zstd"),
            (b"BZh91AY&SY\x12", "application/x-bzip2"),
            (&tar, "application/x-tar"),
            (b"\x7fELF\x02\x01\x01", "application/x-executable"),
            (b"SQLite format 3\0\x10\0", "application/vnd.sqlite3"),
            (b"age-encryption.org/v1\n-> X25519 abc\n", "application/age"),
        ];
        for (start, wanted) in cases {
            let found = sniff(start);
            assert_eq!(found.mime, Some(*wanted));
            assert!(!found.text, "{wanted} is not text");
        }
    }

    #[test]
    fn formats_that_are_text_stay_text() {
        for (start, wanted) in [
            (
                b"%!PS-Adobe-3.0\n%%Pages: 1\n".as_slice(),
                "application/postscript",
            ),
            (b"<?xml version=\"1.0\"?>\n<svg/>\n", "application/xml"),
            (b"{\\rtf1\\ansi Hello}\n", "application/rtf"),
            (
                b"-----BEGIN AGE ENCRYPTED FILE-----\nYWdl\n",
                "application/age",
            ),
            (
                b"-----BEGIN PGP MESSAGE-----\n\nhQEM\n",
                "application/pgp-encrypted",
            ),
        ] {
            assert_eq!(
                sniff(start),
                Sniffed {
                    mime: Some(wanted),
                    text: true
                }
            );
        }
        // Unless they are something else: UTF-16 that starts the same.
        assert!(!sniff(b"<?xml\0 \0v\0").text);
    }

    #[test]
    fn text_has_no_signature_and_is_text() {
        let text = Sniffed {
            mime: None,
            text: true,
        };
        assert_eq!(sniff(b""), text);
        assert_eq!(sniff(b"fn main() {}\n"), text);
        assert_eq!(sniff("sm\u{f6}rg\u{e5}s\n".as_bytes()), text);
        // Latin-1, which is read as far as it can be.
        assert_eq!(sniff(b"sm\xf6rg\xe5s\n"), text);
        // UTF-8 that the end of what was read cuts in two.
        assert_eq!(sniff(&"\u{e5}".as_bytes()[..1]), text);
        // A log with colours, and a form feed.
        assert_eq!(sniff(b"\x1b[31mred\x1b[0m\n\x0c\n"), text);
        // A name is not enough to be a format.
        assert_eq!(sniff(b"BZh is no archive\n"), text);
        assert_eq!(sniff(b"RIFF and no more\n"), text);
        assert_eq!(mime(b"GIF"), None);
    }

    #[test]
    fn a_nul_byte_is_not_text() {
        let found = sniff(b"CD001\0\0\0");
        assert_eq!(
            found,
            Sniffed {
                mime: None,
                text: false
            }
        );
        // UTF-16, which the editor does not read.
        assert!(!sniff(b"\xff\xfeh\0i\0").text);
    }
}

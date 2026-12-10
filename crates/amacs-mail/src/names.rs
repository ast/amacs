//! The names of mailboxes.
//!
//! IMAP writes them in a UTF-7 of its own (RFC 3501, 5.1.3): the printable
//! chars of ASCII as they are, `&` as `&-`, and everything else as UTF-16
//! in a base64 that has `,` for `/`, between `&` and `-`. A request names a
//! mailbox as the server wrote it; people see it decoded.

/// The name as people read it. What is not written as the rules say stays
/// as it is.
pub fn decode(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('-') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let coded = &after[..end];
        if coded.is_empty() {
            out.push('&');
        } else {
            match decode_utf16(coded) {
                Some(text) => out.push_str(&text),
                None => out.push_str(&rest[start..start + end + 2]),
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The text of the base64 between `&` and `-`.
fn decode_utf16(coded: &str) -> Option<String> {
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut bytes = Vec::new();
    for c in coded.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b',' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    String::from_utf16(&units).ok()
}

/// The parts of a name between the server's mark for levels.
pub fn path(name: &str, delimiter: Option<&str>) -> Vec<String> {
    match delimiter.filter(|delimiter| !delimiter.is_empty()) {
        Some(delimiter) => name.split(delimiter).map(decode).collect(),
        None => vec![decode(name)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_decoded_from_the_utf_7_of_imap() {
        assert_eq!(decode("INBOX"), "INBOX");
        assert_eq!(decode("R&AOQ-kningar"), "Räkningar");
        assert_eq!(decode("Tom &- Jerry"), "Tom & Jerry");
        assert_eq!(decode("&ZeVnLIqe-"), "日本語");
        assert_eq!(decode("&2D3eAA-"), "😀");
        // What is not as the rules say stays.
        assert_eq!(decode("a&b"), "a&b");
        assert_eq!(decode("a&!!-b"), "a&!!-b");
    }

    #[test]
    fn a_name_has_parts() {
        assert_eq!(
            path("Folders/R&AOQ-kningar", Some("/")),
            ["Folders", "Räkningar"]
        );
        assert_eq!(path("INBOX", Some("/")), ["INBOX"]);
        assert_eq!(path("a/b", None), ["a/b"]);
    }
}

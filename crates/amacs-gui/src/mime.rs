//! The types by which programs hand text and files to each other, through
//! the clipboard, the primary selection and drags.

use std::path::Path;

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

/// The type that marks a selection as one that the editor on this socket
/// made, which every window of that editor knows and no other program
/// offers: such a selection is not another program's copy, and is not
/// said to the editor as one.
pub fn own_type(socket: &Path) -> String {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;
    let mut name = String::from("application/x-amacs-selection;socket=");
    for byte in socket.as_os_str().as_bytes() {
        // Writing to a string does not fail.
        let _ = write!(name, "{byte:02x}");
    }
    name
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
    fn each_socket_has_a_type_of_its_own() {
        let one = own_type(Path::new("/run/user/1000/amacs/server.sock"));
        let other = own_type(Path::new("/run/user/1000/amacs/dev.sock"));
        assert_ne!(one, other);
        assert!(one.starts_with("application/x-amacs-selection;socket=2f72756e"));
        assert!(one.is_ascii());
    }
}

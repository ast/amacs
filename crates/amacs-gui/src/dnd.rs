//! What other programs drop on the window: the files that a drag offers as
//! a `text/uri-list`.

/// The type of what a drag of files offers.
pub const URI_LIST: &str = "text/uri-list";
/// The types of text that a drag offers, the one we like best first.
const TEXT_TYPES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];

/// What a drag carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    Text,
}

/// What to take of the types that a drag offers, and by which type: files
/// before text, since a drag of files from a file manager offers its names
/// as text too.
pub fn choose(offered: &[String]) -> Option<(Kind, &'static str)> {
    let has = |wanted: &str| offered.iter().any(|offer| offer == wanted);
    if has(URI_LIST) {
        return Some((Kind::Files, URI_LIST));
    }
    TEXT_TYPES
        .into_iter()
        .find(|wanted| has(wanted))
        .map(|wanted| (Kind::Text, wanted))
}

/// The paths of the local files in a `text/uri-list`: one address per line,
/// those that start with `#` being comments. Addresses of other kinds than
/// files, and files of other hosts, are left out.
pub fn paths(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| url::Url::parse(line).ok())
        .filter(|url| matches!(url.host_str(), None | Some("" | "localhost")))
        .filter_map(|url| url.to_file_path().ok())
        .filter_map(|path| path.into_os_string().into_string().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Kind, choose, paths};

    fn offered(types: &[&str]) -> Vec<String> {
        types.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn files_are_taken_before_text() {
        assert_eq!(
            choose(&offered(&["text/plain", "text/uri-list"])),
            Some((Kind::Files, "text/uri-list"))
        );
        assert_eq!(
            choose(&offered(&["text/plain", "text/plain;charset=utf-8"])),
            Some((Kind::Text, "text/plain;charset=utf-8"))
        );
        assert_eq!(choose(&offered(&["image/png"])), None);
    }

    #[test]
    fn file_addresses_become_paths() {
        assert_eq!(
            paths("file:///home/a/one%20two.txt\r\n# note\r\nfile://localhost/tmp/b\r\n"),
            ["/home/a/one two.txt", "/tmp/b"]
        );
    }

    #[test]
    fn other_addresses_are_left_out() {
        assert_eq!(
            paths("https://example.org/x\nfile://other-host/etc/passwd\nnot an address\n"),
            Vec::<String>::new()
        );
    }
}

//! What other programs drop on the window: files, which a drag offers as
//! a list of their addresses, and text.

use amacs_proto::DropKind;

use crate::mime::{URI_LIST, text_type};

/// What to take of the types that a drag offers, and by which type: files
/// before text, since a drag of files from a file manager offers its names
/// as text too.
pub fn choose(offered: &[String]) -> Option<(DropKind, &'static str)> {
    if offered.iter().any(|offer| offer == URI_LIST) {
        return Some((DropKind::Files, URI_LIST));
    }
    text_type(offered).map(|wanted| (DropKind::Text, wanted))
}

/// What a list of addresses is as text, when none of them is a file that
/// can be visited, as for a link dragged out of a browser: the addresses,
/// one a line.
pub fn addresses(list: &str) -> String {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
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

/// The list of the addresses of some files, as a drag of them out to
/// another program offers it: one a line. A name that is no full name of
/// a file is left out.
pub fn uri_list(paths: &[String]) -> String {
    paths
        .iter()
        .filter_map(|path| url::Url::from_file_path(path).ok())
        .map(|url| format!("{url}\r\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use amacs_proto::DropKind;

    use super::{addresses, choose, paths, uri_list};

    #[test]
    fn names_of_files_become_addresses_and_back() {
        let files = ["/home/a/one two.txt".to_owned(), "/tmp/ö#1".to_owned()];
        let list = uri_list(&files);
        assert!(
            list.starts_with("file:///home/a/one%20two.txt\r\n"),
            "{list}"
        );
        assert_eq!(paths(&list), files);
        assert_eq!(uri_list(&["not/a/full/name".to_owned()]), "");
    }

    #[test]
    fn a_list_without_files_is_its_addresses_as_text() {
        let list = "# from a browser\r\nhttps://example.org/a\r\nhttps://example.org/b\r\n";
        assert_eq!(paths(list), Vec::<String>::new());
        assert_eq!(
            addresses(list),
            "https://example.org/a\nhttps://example.org/b"
        );
        assert_eq!(addresses("\r\n# only a note\r\n"), "");
    }

    fn offered(types: &[&str]) -> Vec<String> {
        types.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn files_are_taken_before_text() {
        assert_eq!(
            choose(&offered(&["text/plain", "text/uri-list"])),
            Some((DropKind::Files, "text/uri-list"))
        );
        assert_eq!(
            choose(&offered(&["text/plain", "text/plain;charset=utf-8"])),
            Some((DropKind::Text, "text/plain;charset=utf-8"))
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

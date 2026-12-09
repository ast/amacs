//! What other programs drop on the window: the files that a drag offers as
//! a `text/uri-list`.

/// The type of what a drag of files offers.
pub const URI_LIST: &str = "text/uri-list";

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
    use super::paths;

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

//! The messages that were fetched, kept on disk so that they are fetched
//! once.
//!
//! Each is a file of its own, the message as it was sent (RFC 5322), under
//! `$XDG_CACHE_HOME/amacs/mail`:
//!
//!   <account>/<mailbox>/<uidvalidity>/<uid>.eml
//!
//! The uid with the mailbox's uidvalidity names one message for good, by
//! the rules of IMAP, so a file is never wrong, only not needed any more.
//! When the server gives a mailbox a new uidvalidity its old uids mean
//! nothing, and the directory of the old one is removed. Everything here
//! can be deleted at any time: it is fetched again. A message that is
//! moved is removed here, and so is one that was fetched long ago.

use std::path::{Path, PathBuf};

/// Where the messages of all accounts are kept, by the XDG rules, or why
/// there is no such place.
pub fn root_of_environment() -> Result<PathBuf, String> {
    root(
        std::env::var("XDG_CACHE_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

fn root(xdg_cache_home: Option<&str>, home: Option<&str>) -> Result<PathBuf, String> {
    // The rules say that a path that is not absolute is to be ignored.
    fn absolute(path: Option<&str>) -> Option<&Path> {
        path.map(Path::new).filter(|path| path.is_absolute())
    }
    let base = match absolute(xdg_cache_home) {
        Some(path) => path.to_owned(),
        None => match absolute(home) {
            Some(home) => home.join(".cache"),
            None => {
                return Err(
                    "There is no place to keep messages: set XDG_CACHE_HOME or HOME.".to_owned(),
                );
            }
        },
    };
    Ok(base.join("amacs").join("mail"))
}

/// A name of an account or a mailbox as one name of a file: what could
/// lead out of the directory, or is no part of a name, is written as its
/// bytes in hex after a percent sign.
fn file_name(name: &str) -> String {
    let mut out = String::new();
    for (index, byte) in name.bytes().enumerate() {
        let plain = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'@' | b'+')
            || (byte == b'.' && index > 0);
        if plain {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() {
        out.push('%');
    }
    out
}

/// The cache of all accounts.
#[derive(Clone, Debug)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn mailbox(&self, account: &str, mailbox: &str) -> PathBuf {
        self.root.join(file_name(account)).join(file_name(mailbox))
    }

    /// Where a message is, or would be.
    pub fn path(&self, account: &str, mailbox: &str, validity: u32, uid: u32) -> PathBuf {
        self.mailbox(account, mailbox)
            .join(validity.to_string())
            .join(format!("{uid}.eml"))
    }

    /// The directory for the files that came with a message, when they
    /// are written out to be opened.
    pub fn files(&self, account: &str, mailbox: &str, validity: u32, uid: u32) -> PathBuf {
        self.mailbox(account, mailbox)
            .join(validity.to_string())
            .join(format!("{uid}.files"))
    }

    /// The message, if it is here.
    pub fn read(&self, account: &str, mailbox: &str, validity: u32, uid: u32) -> Option<Vec<u8>> {
        std::fs::read(self.path(account, mailbox, validity, uid)).ok()
    }

    /// Keeps a message. It is written beside its place and then moved
    /// there, so that a file that is there is whole.
    pub fn write(
        &self,
        account: &str,
        mailbox: &str,
        validity: u32,
        uid: u32,
        message: &[u8],
    ) -> std::io::Result<PathBuf> {
        let path = self.path(account, mailbox, validity, uid);
        let dir = path.parent().expect("a message is in a directory");
        std::fs::create_dir_all(dir)?;
        let partial = dir.join(format!("{uid}.eml.part"));
        std::fs::write(&partial, message)?;
        std::fs::rename(&partial, &path)?;
        Ok(path)
    }

    /// Removes what is kept of one message: it is in its mailbox no more.
    pub fn forget(&self, account: &str, mailbox: &str, validity: u32, uid: u32) {
        let _ = std::fs::remove_file(self.path(account, mailbox, validity, uid));
        let _ = std::fs::remove_dir_all(self.files(account, mailbox, validity, uid));
    }

    /// Removes the messages that were fetched longer ago than some time,
    /// with their files, so that what is kept does not grow for good. One
    /// that is wanted again is fetched again.
    pub fn forget_old(&self, age: std::time::Duration) {
        let Some(limit) = std::time::SystemTime::now().checked_sub(age) else {
            return;
        };
        let inside = |dir: &Path| -> Vec<PathBuf> {
            std::fs::read_dir(dir)
                .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
                .unwrap_or_default()
        };
        // Accounts, their mailboxes, the validities of those.
        let mut dirs = vec![self.root.clone()];
        for _ in 0..3 {
            dirs = dirs.iter().flat_map(|dir| inside(dir)).collect();
        }
        for dir in dirs {
            for path in inside(&dir) {
                let old = path.extension().is_some_and(|extension| extension == "eml")
                    && std::fs::metadata(&path)
                        .and_then(|meta| meta.modified())
                        .is_ok_and(|written| written < limit);
                if old {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_dir_all(path.with_extension("files"));
                }
            }
        }
    }

    /// Removes what is kept of a mailbox under another uidvalidity than
    /// the one that it has now.
    pub fn forget_others(&self, account: &str, mailbox: &str, validity: u32) {
        let Ok(entries) = std::fs::read_dir(self.mailbox(account, mailbox)) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name() != validity.to_string().as_str() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_is_the_one_of_the_xdg_rules() {
        assert_eq!(
            root(Some("/c"), Some("/home/u")).unwrap(),
            Path::new("/c/amacs/mail")
        );
        assert_eq!(
            root(None, Some("/home/u")).unwrap(),
            Path::new("/home/u/.cache/amacs/mail")
        );
        // A path that is not absolute is ignored.
        assert_eq!(
            root(Some("cache"), Some("/home/u")).unwrap(),
            Path::new("/home/u/.cache/amacs/mail")
        );
        assert!(root(None, None).is_err());
    }

    #[test]
    fn a_name_cannot_lead_out_of_the_cache() {
        assert_eq!(file_name("a.b@example.org"), "a.b@example.org");
        assert_eq!(file_name("Folders/Bills"), "Folders%2FBills");
        assert_eq!(file_name(".."), "%2E.");
        assert_eq!(file_name("R&AOQ-k"), "R%26AOQ-k");
        assert_eq!(file_name(""), "%");
    }

    #[test]
    fn a_message_is_kept_under_its_uid_and_the_validity_of_its_mailbox() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_owned());
        assert_eq!(cache.read("a@b", "INBOX", 7, 30), None);
        let path = cache
            .write("a@b", "INBOX", 7, 30, b"Subject: x\r\n\r\nbody")
            .unwrap();
        assert!(path.ends_with("a@b/INBOX/7/30.eml"), "{}", path.display());
        assert_eq!(
            cache.read("a@b", "INBOX", 7, 30).as_deref(),
            Some(&b"Subject: x\r\n\r\nbody"[..])
        );
        // Another validity is another mailbox, as far as uids go.
        assert_eq!(cache.read("a@b", "INBOX", 8, 30), None);
        cache.write("a@b", "INBOX", 8, 1, b"new").unwrap();
        // One message is forgotten with its files, and so are old ones.
        cache.write("a@b", "INBOX", 8, 2, b"two").unwrap();
        let files = cache.files("a@b", "INBOX", 8, 2);
        std::fs::create_dir_all(files.join("0")).unwrap();
        cache.forget("a@b", "INBOX", 8, 2);
        assert_eq!(cache.read("a@b", "INBOX", 8, 2), None);
        assert!(!files.exists());
        cache.forget_old(std::time::Duration::from_secs(3600));
        assert!(cache.read("a@b", "INBOX", 8, 1).is_some());
        cache.write("a@b", "Sent", 3, 4, b"four").unwrap();
        cache.forget_old(std::time::Duration::ZERO);
        assert_eq!(cache.read("a@b", "Sent", 3, 4), None);
        assert_eq!(cache.read("a@b", "INBOX", 8, 1), None);
        cache.write("a@b", "INBOX", 8, 1, b"new").unwrap();
        cache.forget_others("a@b", "INBOX", 8);
        assert_eq!(cache.read("a@b", "INBOX", 7, 30), None);
        assert_eq!(
            cache.read("a@b", "INBOX", 8, 1).as_deref(),
            Some(&b"new"[..])
        );
    }
}

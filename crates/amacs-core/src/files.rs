//! Visiting and saving files.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use amacs_text::Text;

use crate::buffer::{Buffer, BufferId};
use crate::editor::Editor;
use crate::error::{CmdError, CmdResult};
use crate::file_system::{self, FileSystem};
use crate::file_type::{SNIFFED_BYTES, Sniffed, sniff};
use crate::script::{BUFFER_SECRET, LARGE_FILE_THRESHOLD, PERSISTENT_UNDO, Value};

/// Expands a leading `~` and resolves a relative path against `base`,
/// without touching the file system.
pub fn expand_path(path: &str, base: &Path) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expanded = match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    };
    base.join(expanded)
}

/// Expands a file name that a person typed, as [`expand_path`] does, after
/// dropping what they typed over: as in Emacs, `//` and `/~` start the
/// name anew, so that `~/src//ssh:host:/etc` is `/ssh:host:/etc` and
/// nothing has to be deleted first.
pub fn expand_typed_path(path: &str, base: &Path) -> PathBuf {
    expand_path(typed_name(path), base)
}

/// What is left of a file name that a person typed when what they typed
/// over is dropped: see [`expand_typed_path`].
pub fn typed_name(path: &str) -> &str {
    let root = path.rfind("//").map(|at| at + 1);
    let home = path
        .rmatch_indices("/~")
        .map(|(at, _)| at + 1)
        .find(|at| matches!(path[at + 1..].chars().next(), None | Some('/')));
    &path[root.max(home).unwrap_or(0)..]
}

/// Shortens a path under the home directory to `~/...` for display.
pub fn abbreviate_path(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A size in bytes as a person reads it: `812`, `4.2K`, `700M`.
pub fn format_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut units = ["", "K", "M", "G", "T"].into_iter();
    let mut unit = units.next().unwrap_or("");
    while size >= 1024.0 {
        match units.next() {
            Some(next) => unit = next,
            None => break,
        }
        size /= 1024.0;
    }
    if unit.is_empty() || size >= 10.0 {
        format!("{size:.0}{unit}")
    } else {
        format!("{size:.1}{unit}")
    }
}

/// What a file is, as far as reading it into a buffer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Text of a size that is read without a thought, or no file yet.
    Text,
    /// Not text: reading it would show nothing of use. With the kind of
    /// file that it is, if its start says.
    Binary(Option<&'static str>),
    /// Text of so many bytes that reading it holds the editor up.
    Large(u64),
}

/// What a file is, from its start: its kind, if a signature says, and
/// whether it is text. Only the start is read. See [`sniff`].
pub fn file_type(path: &Path) -> io::Result<Sniffed> {
    // Reading a pipe or a device may never end, and says nothing of it.
    // On another host the question is a trip there, and is not asked.
    if !file_system::is_remote(path) && !file_system::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut start = Vec::with_capacity(SNIFFED_BYTES as usize);
    file_system::read_with(path, |file| {
        file.take(SNIFFED_BYTES).read_to_end(&mut start)
    })?;
    Ok(sniff(&start))
}

/// Reads a file as UTF-8. Text that is not valid UTF-8 is decoded lossily;
/// the flag reports that, since saving such text would change the file.
fn read_text(path: &Path) -> io::Result<(Text, bool)> {
    match file_system::read_with(path, |file| Text::from_reader(file)) {
        Ok(text) => Ok((text, false)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            let bytes = file_system::read(path)?;
            Ok((Text::from(&*String::from_utf8_lossy(&bytes)), true))
        }
        Err(error) => Err(error),
    }
}

/// What a file is, from what a look at it gave. Text up to `limit` bytes
/// is read without a thought.
fn kind_of(path: &Path, meta: Option<&file_system::Metadata>, limit: Option<u64>) -> FileKind {
    let Some(meta) = meta.filter(|meta| meta.is_file()) else {
        return FileKind::Text;
    };
    // A file that cannot be looked at counts as text: reading it says why.
    if let Ok(found) = file_type(path)
        && !found.text
    {
        return FileKind::Binary(found.mime);
    }
    match limit {
        Some(limit) if meta.len > limit => FileKind::Large(meta.len),
        _ => FileKind::Text,
    }
}

/// What there was to visit under a name.
pub(crate) enum Fetched {
    /// A directory, which the file manager shows.
    Directory(PathBuf),
    /// Text of so many bytes that reading it has to be asked for.
    Large(PathBuf, u64),
    /// A file and its text, or a name with no file yet.
    File {
        path: PathBuf,
        text: Text,
        /// The file is not valid UTF-8, and the text is not what it holds.
        lossy: bool,
        is_new: bool,
        modified: Option<SystemTime>,
        /// The text's [`Text::content_hash`], if it was worked out where
        /// the file was read: it takes long for a long text, and says
        /// whether the undo history on disk is of this text.
        hash: Option<u64>,
    },
}

/// Looks at what a name leads to, and reads it if it is text that is not
/// larger than `limit` bytes, or of any size with `anyway`. An error is
/// what to tell the user. This touches no editor state: a file on another
/// host is fetched on a thread of its own.
pub(crate) fn fetch(path: &Path, anyway: bool, limit: Option<u64>) -> Result<Fetched, String> {
    let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let cannot_open = |error: io::Error| format!("Cannot open {}: {error}", abbreviate_path(&path));
    let meta = match file_system::metadata(&path) {
        Ok(meta) => Some(meta),
        // Of a local file, reading it says what is wrong. Of a remote
        // one, what is wrong may be the way there.
        Err(error) if error.kind() != io::ErrorKind::NotFound && file_system::is_remote(&path) => {
            return Err(cannot_open(error));
        }
        Err(_) => None,
    };
    if meta.is_some_and(|meta| meta.is_dir()) {
        return Ok(Fetched::Directory(path));
    }
    match kind_of(&path, meta.as_ref(), limit) {
        FileKind::Binary(mime) => {
            return Err(format!(
                "{} is {}not text ({})",
                abbreviate_path(&path),
                mime.map(|mime| format!("{mime}, ")).unwrap_or_default(),
                format_size(meta.map_or(0, |meta| meta.len))
            ));
        }
        FileKind::Large(size) if !anyway => return Ok(Fetched::Large(path, size)),
        FileKind::Large(_) | FileKind::Text => {}
    }
    let (text, lossy, is_new) = match read_text(&path) {
        Ok((text, lossy)) => (text, lossy, false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Text::new(), false, true),
        Err(error) => return Err(cannot_open(error)),
    };
    let modified = if is_new {
        None
    } else {
        meta.and_then(|meta| meta.modified)
    };
    let hash = Some(text.content_hash());
    Ok(Fetched::File {
        path,
        text,
        lossy,
        is_new,
        modified,
        hash,
    })
}

/// A file of this many bytes or more is read on a thread of its own, where
/// there is Scheme to show it when it is there: reading it takes long
/// enough to be felt, some ten milliseconds and up.
const BACKGROUND_READ_BYTES: u64 = 4 << 20;

/// Files on other hosts that buffers visit are looked at this often, to
/// see whether another program has changed them. Local ones are looked at
/// far more often; this costs an answer from the host each time.
const REMOTE_REVERT_INTERVAL: Duration = Duration::from_secs(30);

/// What a directory holds, for the file manager: see `directory-entries`
/// in the Scheme that is part of the editor.
pub struct Listed {
    name: String,
    is_dir: bool,
    size: u64,
    /// When it was last changed, in seconds since 1970.
    changed: u64,
    link: Option<PathBuf>,
    runs: bool,
}

impl From<Listed> for Value {
    fn from(entry: Listed) -> Self {
        Value::List(vec![
            entry.name.into(),
            Value::sym(if entry.is_dir { "directory" } else { "file" }),
            Value::Int(entry.size as i64),
            Value::Int(entry.changed as i64),
            entry.link.map(|target| target.display().to_string()).into(),
            entry.runs.into(),
        ])
    }
}

/// What a directory holds, in order of name. A link counts as what it
/// leads to.
pub fn list_directory(directory: &Path) -> io::Result<Vec<Listed>> {
    let listed = file_system::read_dir(directory)?;
    // What a link leads to says what it is, if it leads anywhere;
    // nothing else needs a second look. The links are asked about
    // together, which on another host is one wait and not one each.
    let links: Vec<std::ffi::OsString> = listed
        .iter()
        .filter(|entry| entry.metadata.is_none_or(|own| own.is_symlink()))
        .map(|entry| entry.name.clone())
        .collect();
    let mut looked = file_system::links(directory, &links)?.into_iter();
    let mut entries = Vec::new();
    for entry in listed {
        let own = entry.metadata;
        let is_link = own.is_some_and(|own| own.is_symlink());
        let (link, followed) = match own {
            Some(own) if !is_link => (None, Some(own)),
            _ => {
                let (target, followed) = looked.next().unwrap_or((None, None));
                (target.filter(|_| is_link), followed.or(own))
            }
        };
        let (is_dir, size, changed, runs) = followed.map_or((false, 0, 0, false), |meta| {
            let changed = meta
                .modified
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            (meta.is_dir(), meta.len, changed, meta.is_executable())
        });
        entries.push(Listed {
            name: entry.name.to_string_lossy().into_owned(),
            is_dir,
            size,
            changed,
            link,
            runs,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// Work on files that Scheme starts and waits for: see `%start-file-job`.
pub enum FileJob {
    /// See [`file_system::copy`].
    Copy(PathBuf, PathBuf),
    /// See [`file_system::move_to`].
    Move(PathBuf, PathBuf),
    /// Renaming on one host, to a name that nothing has.
    Rename(PathBuf, PathBuf),
    Delete(PathBuf),
    /// See [`list_directory`].
    List(PathBuf),
    /// Finding a directory: its name, with the path made whole if it was
    /// one from the home directory there.
    Directory(PathBuf),
}

/// What a [`FileJob`] came to.
enum Outcome {
    Nothing,
    Name(PathBuf),
    Entries(Vec<Listed>),
}

impl FileJob {
    /// Whether the work is a copy or a move, which may take long and is
    /// counted and can be stopped.
    fn is_transfer(&self) -> bool {
        matches!(self, Self::Copy(..) | Self::Move(..))
    }

    fn run(self, progress: Option<&file_system::Progress>) -> Result<Outcome, String> {
        let said = |verb: &str, path: &Path| {
            let about = format!("cannot {verb} {}", abbreviate_path(path));
            move |error: io::Error| format!("{about}: {error}")
        };
        match self {
            Self::Copy(from, to) => file_system::copy_with(&from, &to, progress)
                .map(|()| Outcome::Nothing)
                .map_err(said("copy", &from)),
            Self::Move(from, to) => file_system::move_to_with(&from, &to, progress)
                .map(|()| Outcome::Nothing)
                .map_err(said("move", &from)),
            Self::Rename(from, to) => {
                if file_system::symlink_metadata(&to).is_ok() {
                    return Err(format!("{} exists already", to.display()));
                }
                file_system::rename(&from, &to)
                    .map(|()| Outcome::Nothing)
                    .map_err(said("rename", &from))
            }
            Self::Delete(path) => file_system::delete(&path)
                .map(|()| Outcome::Nothing)
                .map_err(said("delete", &path)),
            Self::List(path) => list_directory(&path)
                .map(Outcome::Entries)
                .map_err(said("read", &path)),
            Self::Directory(path) => {
                // A path that does not start at the top starts at the
                // home directory there, which only the host can name.
                let whole = match file_system::split(&path) {
                    Some((_, at)) if !at.is_absolute() => {
                        file_system::canonicalize(&path).map_err(said("find", &path))?
                    }
                    _ => path,
                };
                match file_system::metadata(&whole) {
                    Ok(meta) if meta.is_dir() => Ok(Outcome::Name(whole)),
                    Ok(_) => Err(format!("{} is not a directory", whole.display())),
                    Err(error) => Err(said("read", &whole)(error)),
                }
            }
        }
    }
}

/// Something that a thread in the background has finished.
enum Done {
    Job {
        promise: u64,
        outcome: Result<Outcome, String>,
    },
    Fetched {
        promise: u64,
        outcome: Result<Fetched, String>,
    },
    Written {
        promise: u64,
        buffer: BufferId,
        /// The state of the buffer that was written.
        tick: u64,
        unformatted: Option<String>,
        /// The name of the file as the host has it, and its time there.
        outcome: Result<(PathBuf, Option<SystemTime>), String>,
    },
    Reread {
        buffer: BufferId,
        file: PathBuf,
        /// Nobody asked: the file was only looked at for changes.
        unasked: bool,
        /// `None` if the file is as it was.
        outcome: Result<Option<(Text, bool, Option<SystemTime>)>, String>,
    },
}

/// The work on files that goes on in the background: reading and writing
/// those on other hosts.
pub(crate) struct FileJobs {
    sender: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    /// Buffers whose files are being read again.
    rereading: HashSet<BufferId>,
    remote_revert_due: Option<Instant>,
    /// How far the copies and moves that are going on have come, by
    /// their promises.
    transfers: HashMap<u64, Arc<file_system::Progress>>,
}

impl Default for FileJobs {
    fn default() -> Self {
        let (sender, done) = mpsc::channel();
        Self {
            sender,
            done,
            rereading: HashSet::new(),
            remote_revert_due: None,
            transfers: HashMap::new(),
        }
    }
}

/// Writes `text` to `path` so that a crash cannot leave a half-written file.
fn write_atomically(path: &Path, text: &Text) -> io::Result<()> {
    file_system::write_atomically(path, |out| text.write_to(out))
}

/// Writes auto-save data, creating the directory for the user only.
/// Whatever the file, its auto-save data is on this machine.
fn write_auto_save(path: &Path, text: &Text) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    file_system::Local.write_atomically(path, &mut |out| text.write_to(out))
}

pub fn modified_time(path: &Path) -> Option<SystemTime> {
    file_system::metadata(path).ok()?.modified
}

/// File name under the auto-save directory for a visited file: the path
/// with `/` written as `!`, and `!` doubled so that the mapping is unique.
fn auto_save_name(file: &Path) -> String {
    file.to_string_lossy().replace('!', "!!").replace('/', "!")
}

impl Editor {
    /// Sets the directory for data that outlives the process, such as
    /// auto-save files. Without one, nothing is auto-saved.
    pub fn set_state_directory(&mut self, dir: Option<PathBuf>) {
        if let Some(dir) = &dir {
            self.history = crate::history::History::load(dir);
        }
        self.state_directory = dir;
    }

    /// Writes input history, the list of recent files and what is new of
    /// the telemetry to the state directory, if they have changed.
    pub fn save_state(&mut self) {
        let Some(dir) = self.state_directory.clone() else {
            return;
        };
        if let Err(error) = self.history.save(&dir) {
            self.message(format!("Cannot save history: {error}"));
        }
        if let Err(error) = self.telemetry.save(&dir) {
            self.message(format!("Cannot save telemetry: {error}"));
        }
    }

    // Telemetry

    /// Notes that something ran and how long it took, unless the
    /// `telemetry` option is off. The kind says what it is, such as
    /// "command" or "hook".
    pub fn note_time(&mut self, kind: &str, name: &str, took: std::time::Duration) {
        self.note_times(kind, name, 1, took);
    }

    /// The same for something that ran `count` times.
    pub fn note_times(&mut self, kind: &str, name: &str, count: u64, took: std::time::Duration) {
        if !matches!(self.global_option("telemetry"), Some(Value::Bool(false))) {
            self.telemetry.add(kind, name, count, took);
        }
    }

    /// Keeps the telemetry of this editor apart from that of the user's
    /// everyday one, in a file with the name in its own.
    pub fn set_telemetry_name(&mut self, name: &str) {
        self.telemetry.set_name(name);
    }

    /// What ran, as (kind, name, numbers), in this session.
    pub fn telemetry(&self) -> Vec<(String, String, crate::telemetry::Stat)> {
        self.telemetry.session()
    }

    /// What ran in every session that saved to the state directory: of
    /// this editor, or with `everyday` of the one the user works in, which
    /// is another when this one has a name. Without a state directory,
    /// what ran in this session.
    pub fn telemetry_saved(&self, everyday: bool) -> Vec<(String, String, crate::telemetry::Stat)> {
        match &self.state_directory {
            Some(dir) if everyday => self.telemetry.everyday(dir),
            Some(dir) => self.telemetry.all(dir),
            None => self.telemetry.session(),
        }
    }

    /// Forgets what ran, in this session and in the state directory.
    pub fn clear_telemetry(&mut self) -> CmdResult {
        self.telemetry
            .clear(self.state_directory.as_deref())
            .map_err(|error| CmdError::msg(format!("Cannot clear telemetry: {error}")))
    }

    fn auto_save_path(&self, file: &Path) -> Option<PathBuf> {
        let dir = self.state_directory.as_ref()?;
        Some(dir.join("auto-save").join(auto_save_name(file)))
    }

    /// Where the undo history of a visited file is kept, if it is: under
    /// the state directory, unless the `persistent-undo` option is off.
    ///
    /// `buffer` is the buffer whose history it is, if there is one yet:
    /// its own value of the option holds, and a secret buffer has no
    /// history on disk. A file that is being read has no buffer yet, and
    /// the value that holds everywhere is taken.
    fn undo_journal_path(&self, file: &Path, buffer: Option<BufferId>) -> Option<PathBuf> {
        let dir = self.state_directory.as_ref()?;
        let wanted = match buffer {
            Some(id) => {
                !self.is_secret(id)
                    && self.option_for(id, PERSISTENT_UNDO) == Some(Value::Bool(true))
            }
            None => self.global_option(PERSISTENT_UNDO) == Some(Value::Bool(true)),
        };
        if !wanted {
            return None;
        }
        Some(
            dir.join("undo")
                .join(crate::undo_journal::journal_name(file)),
        )
    }

    /// Whether a buffer has undo history that is not on disk yet.
    pub fn undo_journals_due(&self) -> bool {
        self.buffers.values().any(Buffer::undo_journal_due)
    }

    /// Writes the undo history that is not on disk yet to the journals of
    /// the buffers' files, and waits until it is there. It is little to
    /// write, whatever the size of the files: what was done since the last
    /// time.
    pub fn write_undo_journals(&mut self) {
        let mut failure = None;
        let ids: Vec<BufferId> = self.buffers.keys().collect();
        for id in ids {
            // A buffer that was made secret after it got a journal: the
            // journal ends here, with nothing more written to it.
            if self.is_secret(id) {
                self.buffers[id].drop_undo_journal();
                continue;
            }
            let buffer = &mut self.buffers[id];
            if buffer.undo_journal_due()
                && let Err(error) = buffer.write_undo_journal()
            {
                failure = Some(format!("Cannot write the undo history: {error}"));
            }
        }
        if let Some(failure) = failure {
            self.message(failure);
        }
    }

    /// What to tell the user who visits a file that the editor last had
    /// with changes that were not saved.
    fn recovery_note(&self, id: BufferId) -> Option<String> {
        let buffer = &self.buffers[id];
        if buffer.unsaved_state().is_some() {
            Some(format!(
                "{} has changes that were not saved; use M-x recover-this-file",
                buffer.name
            ))
        } else if self.newer_auto_save_of(id).is_some() {
            Some(format!(
                "{} has auto-save data; use M-x recover-this-file",
                buffer.name
            ))
        } else {
            None
        }
    }

    pub(crate) fn remove_auto_save(&self, file: &Path) {
        if let Some(path) = self.auto_save_path(file) {
            // It usually does not exist.
            let _ = fs::remove_file(path);
        }
    }

    /// Writes the modified file-visiting buffers that have changed since
    /// their last auto-save to the auto-save directory, and removes the
    /// auto-save files of buffers that are no longer modified. With `force`,
    /// writes every modified buffer. Returns the number of files written.
    ///
    /// The visited files themselves are never touched.
    pub fn auto_save(&mut self, force: bool) -> usize {
        self.write_undo_journals();
        let ids: Vec<BufferId> = self.buffers.keys().collect();
        let mut written = 0;
        let mut failure = None;
        for id in ids {
            // The text of a secret buffer goes to no file of the editor's.
            if self.is_secret(id) {
                continue;
            }
            let buffer = &self.buffers[id];
            let Some(path) = buffer
                .file
                .as_deref()
                .and_then(|file| self.auto_save_path(file))
            else {
                continue;
            };
            let tick = buffer.tick();
            if !buffer.is_modified() {
                if buffer.auto_saved_tick.is_some() {
                    let _ = fs::remove_file(&path);
                    self.buffers[id].auto_saved_tick = None;
                }
                continue;
            }
            if !force && buffer.auto_saved_tick == Some(tick) {
                continue;
            }
            match write_auto_save(&path, buffer.text()) {
                Ok(()) => {
                    self.buffers[id].auto_saved_tick = Some(tick);
                    written += 1;
                }
                Err(error) => failure = Some(format!("Auto-save failed: {error}")),
            }
        }
        if let Some(message) = failure {
            self.message(message);
        }
        written
    }

    /// The auto-save file for the current buffer, if it exists and is not
    /// older than the visited file.
    fn newer_auto_save(&self) -> Option<PathBuf> {
        self.newer_auto_save_of(self.window().buffer)
    }

    fn newer_auto_save_of(&self, id: BufferId) -> Option<PathBuf> {
        let buffer = &self.buffers[id];
        let file = buffer.file.as_deref()?;
        let path = self.auto_save_path(file)?;
        let saved = modified_time(&path)?;
        // The time that the file had when it was read or written will do
        // for one on another host, which is not asked again for this.
        let on_disk = if file_system::is_remote(file) {
            buffer.disk_mtime
        } else {
            modified_time(file)
        };
        // Timestamps are coarse, so data written just after the file can
        // carry the same time. It is removed on save, so it is still wanted.
        let current = on_disk.is_none_or(|on_disk| saved >= on_disk);
        current.then_some(path)
    }

    /// Brings back the changes that were not saved when the editor last
    /// had the current buffer's file: from the undo history that was kept
    /// on disk, which then has every step of them, or else from the
    /// auto-save data, as one change. It can be undone, and nothing is
    /// written to the visited file.
    pub fn recover_this_file(&mut self) -> CmdResult {
        if let Some(state) = self.buffer().unsaved_state() {
            if let Some(point) = self.buffer_mut().undo_goto(state)? {
                self.set_point(point);
            }
            self.message("Recovered the unsaved changes; save the buffer to keep them");
            return Ok(());
        }
        let path = self
            .newer_auto_save()
            .ok_or_else(|| CmdError::msg("No auto-save data for this buffer"))?;
        let (text, _) = read_text(&path)?;
        let len = self.buffer().len();
        self.delete(0..len)?;
        self.buffer_mut().insert(0, &text.to_string())?;
        self.set_point(0);
        self.message("Recovered from auto-save data; save the buffer to keep it");
        Ok(())
    }

    /// Reads a buffer's file again, replacing the text and forgetting its
    /// undo history. Windows keep their place by line and column. A file
    /// on another host is read in the background, and the buffer changes
    /// when that is done.
    pub fn revert_buffer(&mut self, id: BufferId) -> CmdResult {
        let file = self.buffers[id]
            .file
            .clone()
            .ok_or_else(|| CmdError::msg("This buffer does not visit a file"))?;
        if file_system::is_remote(&file) {
            self.reread(id, file, None);
            return Ok(());
        }
        if self.file_has_handler(&file) {
            // The time is noted now, so that the file is not seen as
            // changed again before its handler has read it.
            self.buffers[id].disk_mtime = modified_time(&file);
            let name = self.buffers[id].name.as_str().into();
            self.queue_named("%revert-handled", vec![name]);
            return Ok(());
        }
        // Text that became something else, as a picture written over a
        // file of notes, is not read: the buffer could only hold
        // nonsense. The time is noted, so that this is said once.
        if matches!(self.file_kind(&file), FileKind::Binary(_)) {
            self.buffers[id].disk_mtime = modified_time(&file);
            return Err(CmdError::msg(format!(
                "{} is no text any more, and was not read again",
                abbreviate_path(&file)
            )));
        }
        let (text, lossy) = read_text(&file).map_err(|error| {
            CmdError::msg(format!("Cannot read {}: {error}", abbreviate_path(&file)))
        })?;
        let modified = modified_time(&file);
        self.reverted(id, text, lossy, modified);
        Ok(())
    }

    /// Makes a buffer hold what was read from its file just now.
    fn reverted(&mut self, id: BufferId, text: Text, lossy: bool, modified: Option<SystemTime>) {
        // Where each window showing the buffer is, as lines and a column.
        let places: Vec<(crate::window::WindowId, usize, usize, usize)> = self
            .windows
            .iter()
            .filter(|(_, window)| window.buffer == id)
            .map(|(window_id, window)| {
                let buffer = &self.buffers[id];
                let old = buffer.text();
                let point = buffer.marker(window.point);
                let line = old.line_of(point);
                let start_line = old.line_of(buffer.marker(window.start));
                (window_id, line, point - old.line_start(line), start_line)
            })
            .collect();
        let buffer = &mut self.buffers[id];
        buffer.reset(text);
        buffer.read_only = lossy;
        buffer.disk_mtime = modified;
        buffer.auto_saved_tick = None;
        let place = |text: &Text, line: usize, column: usize| {
            let line = line.min(text.len_lines() - 1);
            (text.line_start(line) + column).min(text.line_end(line))
        };
        for (window_id, line, column, start_line) in places {
            let window = &self.windows[window_id];
            let (point, start) = (window.point, window.start);
            let buffer = &mut self.buffers[id];
            let pos = place(buffer.text(), line, column);
            buffer.set_marker(point, pos);
            let pos = place(buffer.text(), start_line, 0);
            buffer.set_marker(start, pos);
        }
    }

    /// Runs `work` on a thread of its own, where it may wait for a host
    /// as long as a slow line takes, and takes in what it comes to on the
    /// next [`Editor::poll`].
    fn in_background(&self, work: impl FnOnce() -> Done + Send + 'static) {
        let (sender, waker) = (self.file_jobs.sender.clone(), self.waker.clone());
        std::thread::spawn(move || {
            if sender.send(file_system::patiently(work)).is_ok() {
                waker();
            }
        });
    }

    /// Reads a buffer's file again in the background. With the time that
    /// the file is known to have, only if it has another now, and nothing
    /// is said if that cannot be found out.
    fn reread(&mut self, buffer: BufferId, file: PathBuf, known: Option<Option<SystemTime>>) {
        if !self.file_jobs.rereading.insert(buffer) {
            return;
        }
        let unasked = known.is_some();
        self.in_background(move || {
            // Nobody asked: a host that was left meanwhile is not
            // called again to find out.
            let looked = if unasked && file_system::is_remote(&file) {
                file_system::metadata_if_connected(&file)
                    .unwrap_or_else(|| Err(io::ErrorKind::NotConnected.into()))
            } else {
                file_system::metadata(&file)
            };
            let now = looked.map(|meta| meta.modified);
            let changed = match (&now, known) {
                (_, None) => true,
                (Ok(now), Some(known)) => now.is_some() && *now != known,
                (Err(_), Some(_)) => false,
            };
            let outcome = if changed {
                read_text(&file)
                    .map(|(text, lossy)| Some((text, lossy, now.ok().flatten())))
                    .map_err(|error| format!("Cannot read {}: {error}", abbreviate_path(&file)))
            } else {
                Ok(None)
            };
            Done::Reread {
                buffer,
                file,
                unasked,
                outcome,
            }
        });
    }

    /// Starts visiting a file in the background, as files on other hosts
    /// are visited: returns a promise that resolves, once the file has
    /// been read into a buffer, to a list that starts with `buffer`,
    /// `directory`, `large` or `error`. See `%visit-remote` in the Scheme
    /// that is part of the editor, which shows what was found. What is
    /// typed meanwhile waits for the file if a command asked for it, or
    /// with `hold`, when a person did at a prompt.
    pub fn fetch_file_promise(&mut self, path: PathBuf, anyway: bool, hold: bool) -> u64 {
        let promise = self.new_promise();
        if hold {
            self.hold_input_for(promise, "find-file");
        } else {
            self.await_program(promise);
        }
        let limit = self.large_file_limit();
        self.in_background(move || Done::Fetched {
            promise,
            outcome: fetch(&path, anyway, limit),
        });
        promise
    }

    /// Starts writing the current buffer to a file in the background, as
    /// files on other hosts are written, and makes that its file when it
    /// is done: returns a promise that resolves to `#t`, or to a string
    /// that says what went wrong. The hook that runs before saving is not
    /// run.
    pub fn send_buffer_promise(&mut self, path: PathBuf) -> u64 {
        let promise = self.new_promise();
        self.await_program(promise);
        let unformatted = self.format_before_save();
        // What a formatter or a hook changed just now is part of what is
        // written.
        let point = self.point();
        self.buffer_mut().commit_edits(point);
        let (buffer, tick, text) = (
            self.window().buffer,
            self.buffer().tick(),
            self.text().clone(),
        );
        self.in_background(move || {
            let outcome = write_atomically(&path, &text)
                .map(|()| {
                    let path = file_system::canonicalize(&path).unwrap_or(path.clone());
                    let modified = modified_time(&path);
                    (path, modified)
                })
                .map_err(|error| format!("Cannot write {}: {error}", abbreviate_path(&path)));
            Done::Written {
                promise,
                buffer,
                tick,
                unformatted,
                outcome,
            }
        });
        promise
    }

    /// Starts work on files in the background, as what is on other hosts
    /// needs: returns a promise that resolves to a list of `#t` and what
    /// the work gives, if anything, or of `#f` and what went wrong. What
    /// is typed meanwhile waits, if a command asked for the work.
    pub fn file_job_promise(&mut self, job: FileJob) -> u64 {
        let promise = self.new_promise();
        self.await_program(promise);
        let progress = job.is_transfer().then(|| {
            let progress = Arc::new(file_system::Progress::default());
            self.file_jobs.transfers.insert(promise, progress.clone());
            progress
        });
        self.in_background(move || Done::Job {
            promise,
            outcome: job.run(progress.as_deref()),
        });
        promise
    }

    /// How far a copy or a move that [`Editor::file_job_promise`] started
    /// has come: the bytes copied, the bytes of the files found so far,
    /// the files that are whole, and whether the bytes found are all
    /// there is, as they are for one file. `None` once it is done, and
    /// for other work.
    pub fn file_job_progress(&self, promise: u64) -> Option<(u64, u64, u64, bool)> {
        let progress = self.file_jobs.transfers.get(&promise)?;
        let (bytes, total, files) = progress.counts();
        Some((bytes, total, files, progress.knows_total()))
    }

    /// Stops a copy or a move that is going on, at the next piece of a
    /// file: what is whole stays, the file it was at is not left half
    /// made, and nothing of the original of a move is deleted. Its
    /// promise resolves with what went wrong being that it was
    /// cancelled. Returns whether there was such work.
    pub fn cancel_file_job(&self, promise: u64) -> bool {
        self.file_jobs
            .transfers
            .get(&promise)
            .map(|progress| progress.cancel())
            .is_some()
    }

    /// Notes the host of a file that was reached, so that it is offered
    /// where the name of the next one is typed.
    fn remember_place(&mut self, path: &Path) {
        if let Some((host, _)) = file_system::split(path) {
            self.history.add("remote-places", host);
        }
    }

    /// Takes in what the threads in the background have finished.
    pub(crate) fn file_jobs_poll(&mut self) {
        while let Ok(done) = self.file_jobs.done.try_recv() {
            match done {
                Done::Job { promise, outcome } => {
                    self.file_jobs.transfers.remove(&promise);
                    let result = match outcome {
                        Ok(Outcome::Nothing) => vec![true.into()],
                        Ok(Outcome::Name(path)) => {
                            self.remember_place(&path);
                            vec![true.into(), path.display().to_string().into()]
                        }
                        Ok(Outcome::Entries(entries)) => vec![
                            true.into(),
                            Value::List(entries.into_iter().map(Value::from).collect()),
                        ],
                        Err(problem) => vec![false.into(), problem.into()],
                    };
                    self.resolve_promise(promise, Value::List(result));
                }
                Done::Fetched { promise, outcome } => {
                    let found = match outcome {
                        Ok(Fetched::Directory(path)) => {
                            vec![Value::sym("directory"), path.display().to_string().into()]
                        }
                        Ok(Fetched::Large(path, size)) => vec![
                            Value::sym("large"),
                            format!("{} is {}", abbreviate_path(&path), format_size(size)).into(),
                        ],
                        Ok(file @ Fetched::File { .. }) => {
                            if let Fetched::File { path, .. } = &file {
                                self.remember_place(&path.clone());
                            }
                            let (id, note) = self.adopt(file, false);
                            let recover = self.recovery_note(id);
                            vec![
                                Value::sym("buffer"),
                                self.buffers[id].name.as_str().into(),
                                recover.or(note.map(str::to_owned)).into(),
                            ]
                        }
                        Err(problem) => vec![Value::sym("error"), problem.into()],
                    };
                    self.resolve_promise(promise, Value::List(found));
                }
                Done::Written {
                    promise,
                    buffer,
                    tick,
                    unformatted,
                    outcome,
                } => {
                    let result = match outcome {
                        Ok((path, modified)) => {
                            if self.buffers.contains_key(buffer) {
                                self.written(buffer, path, modified, Some(tick), unformatted);
                            }
                            Value::Bool(true)
                        }
                        Err(problem) => problem.into(),
                    };
                    self.resolve_promise(promise, result);
                }
                Done::Reread {
                    buffer,
                    file,
                    unasked,
                    outcome,
                } => {
                    self.file_jobs.rereading.remove(&buffer);
                    let still = self.buffers.get(buffer).is_some_and(|buffer| {
                        buffer.file.as_deref() == Some(&file) && !(unasked && buffer.is_modified())
                    });
                    match outcome {
                        Ok(Some((text, lossy, modified))) if still => {
                            self.reverted(buffer, text, lossy, modified);
                            let name = &self.buffers[buffer].name;
                            self.message(if unasked {
                                format!("Reverted {name}: its file changed on disk")
                            } else {
                                format!("Reverted {name}")
                            });
                        }
                        Err(problem) if !unasked => self.message(problem),
                        _ => {}
                    }
                }
            }
        }
    }

    /// Reads again the files that another program has changed, for buffers
    /// that have no changes of their own to lose.
    pub(crate) fn auto_revert(&mut self) {
        if !matches!(
            self.option("auto-revert"),
            Ok(value) if value != crate::script::Value::Bool(false)
        ) {
            return;
        }
        let changed: Vec<BufferId> = self
            .buffers
            .iter()
            .filter(|(_, buffer)| {
                let Some(file) = buffer
                    .file
                    .as_deref()
                    .filter(|file| !file_system::is_remote(file))
                else {
                    return false;
                };
                let on_disk = modified_time(file);
                !buffer.is_modified() && on_disk.is_some() && on_disk != buffer.disk_mtime
            })
            .map(|(id, _)| id)
            .collect();
        for id in changed {
            let name = self.buffers[id].name.clone();
            match self.revert_buffer(id) {
                Ok(()) => self.message(format!("Reverted {name}: its file changed on disk")),
                Err(error) => self.message(error.to_string()),
            }
        }
        // Files on other hosts are asked about less often, in the
        // background, and only over a connection that is there: a host
        // that was left is not called again for this.
        let now = Instant::now();
        if self
            .file_jobs
            .remote_revert_due
            .is_some_and(|due| due > now)
        {
            return;
        }
        self.file_jobs.remote_revert_due = Some(now + REMOTE_REVERT_INTERVAL);
        let remote: Vec<(BufferId, PathBuf, Option<SystemTime>)> = self
            .buffers
            .iter()
            .filter(|(_, buffer)| !buffer.is_modified())
            .filter_map(|(id, buffer)| {
                let file = buffer.file.as_ref()?;
                file_system::is_connected(file).then(|| (id, file.clone(), buffer.disk_mtime))
            })
            .collect();
        for (id, file, known) in remote {
            self.reread(id, file, Some(known));
        }
    }

    /// The directory that file names typed by the user are relative to: the
    /// current buffer's directory, or the editor's default directory.
    pub fn working_directory(&self) -> &Path {
        let buffer = self.buffer();
        buffer
            .directory
            .as_deref()
            .or_else(|| buffer.file.as_deref().and_then(Path::parent))
            .unwrap_or(&self.default_directory)
    }

    /// Shows `path` in the selected window, reading it if no buffer visits it
    /// yet. A path that does not exist gives an empty buffer for a new file.
    pub fn find_file(&mut self, path: &Path) -> CmdResult {
        self.find_file_with(path, false)
    }

    /// Visits a file as [`Editor::find_file`] does, also if it is so large
    /// that reading it takes a while.
    pub fn find_file_anyway(&mut self, path: &Path) -> CmdResult {
        self.find_file_with(path, true)
    }

    /// Visits a file and then does something in its buffer, as going to a
    /// place in it. A file that is shown later, because it is read in the
    /// background or by a handler, has that done when it is shown; if it
    /// could not be shown, it is not done. One such errand waits at a
    /// time: a later one takes the place of one that still waits.
    pub fn find_file_then(
        &mut self,
        path: &Path,
        then: impl FnOnce(&mut Editor) -> CmdResult + 'static,
    ) -> CmdResult {
        let later = self.has_script_host()
            && self.buffer_visiting(path).is_none()
            && (file_system::is_remote(path)
                || self.file_is_handled(path)
                || self.reads_in_background(path));
        if !later {
            self.find_file(path)?;
            return then(self);
        }
        self.after_visit = Some((path.to_owned(), Box::new(then)));
        self.queue_named("%visit-then", vec![path.display().to_string().into()]);
        Ok(())
    }

    /// What [`Editor::find_file_then`] left to be done in the buffer of a
    /// file, now that Scheme has shown it: done if the current buffer is
    /// that of the file.
    pub fn after_visit(&mut self, path: &Path) -> CmdResult {
        match self.after_visit.take() {
            Some((waiting, then))
                if waiting == path && self.buffer().file.as_deref() == Some(path) =>
            {
                then(self)
            }
            Some(other) if other.0 != path => {
                self.after_visit = Some(other);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Visits a file for a person who can be asked: about a large one, a
    /// question comes first.
    pub fn find_file_asking(&mut self, path: &Path) -> CmdResult {
        // Of a file on another host, what it is comes with reading it,
        // and the question after that.
        if file_system::is_remote(path) {
            return self.visit_remote(path, false, true);
        }
        let resolved = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if self.buffer_visiting(&resolved).is_none()
            && let FileKind::Large(size) = self.file_kind(&resolved)
        {
            let name = abbreviate_path(&resolved);
            self.ask_yes_no(
                format!("{name} is {}; open it anyway?", format_size(size)),
                move |ed| ed.find_file_anyway(&resolved),
            );
            return Ok(());
        }
        self.find_file(path)
    }

    /// What a file is, as far as reading it into a buffer goes. A file
    /// that cannot be looked at counts as text: reading it says why.
    pub fn file_kind(&self, path: &Path) -> FileKind {
        let meta = file_system::metadata(path).ok();
        kind_of(path, meta.as_ref(), self.large_file_limit())
    }

    /// Whether visiting a file reads it on a thread of its own: a file of
    /// this machine that no buffer visits yet and that is large enough
    /// for reading it to be felt. Without Scheme, which shows the file
    /// when it is there, every file is read at once.
    pub fn reads_in_background(&self, path: &Path) -> bool {
        if !self.has_script_host() || file_system::is_remote(path) || self.file_is_handled(path) {
            return false;
        }
        let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        self.buffer_visiting(&path).is_none()
            && file_system::metadata(&path)
                .is_ok_and(|meta| meta.is_file() && meta.len >= BACKGROUND_READ_BYTES)
    }

    /// The size in bytes above which text is read only when asked to.
    fn large_file_limit(&self) -> Option<u64> {
        match self.option(LARGE_FILE_THRESHOLD) {
            Ok(Value::Int(megabytes)) => Some((megabytes.max(0) as u64) << 20),
            _ => None,
        }
    }

    fn find_file_with(&mut self, path: &Path, anyway: bool) -> CmdResult {
        // A file on another host is read in the background, and shown by
        // Scheme when it is there.
        if file_system::is_remote(path) {
            return self.visit_remote(path, anyway, false);
        }
        // Directories are shown by the file manager, which is Scheme.
        if file_system::is_dir(path) && self.has_script_host() {
            let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
            self.queue_named(
                "%visit-directory",
                vec![Value::Str(path.display().to_string())],
            );
            return Ok(());
        }
        // A file whose bytes are not its text is read by its handler.
        if self.file_is_handled(path) {
            let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
            if let Some(id) = self.buffer_visiting(&path) {
                self.switch_to_buffer(id);
            } else {
                self.queue_named(
                    "%visit-handled",
                    vec![Value::Str(path.display().to_string())],
                );
            }
            return Ok(());
        }
        // A file that takes a while to read is read in the background
        // as one on another host is, and shown by Scheme when it is
        // there. What is typed meanwhile waits for it.
        if self.reads_in_background(path) {
            let name = path.display().to_string();
            self.queue_named(
                "%visit-remote",
                vec![name.into(), anyway.into(), false.into(), true.into()],
            );
            return Ok(());
        }
        let (id, note) = self.visit_file(path, anyway)?;
        self.switch_to_buffer(id);
        if let Some(note) = note {
            self.message(note);
        }
        if self.buffer().file.is_some()
            && let Some(note) = self.recovery_note(self.window().buffer)
        {
            self.message(note);
        }
        Ok(())
    }

    /// Shows a file on another host: at once if a buffer visits it under
    /// this name, and else when Scheme has had it read in the background.
    /// With `ask`, a large file is asked about; without, it is an error
    /// unless `anyway`.
    fn visit_remote(&mut self, path: &Path, anyway: bool, ask: bool) -> CmdResult {
        if let Some(id) = self.buffer_visiting(path) {
            self.switch_to_buffer(id);
            return Ok(());
        }
        if !self.has_script_host() {
            return Err(CmdError::msg(
                "Files on other hosts are not visited without Scheme",
            ));
        }
        let name = path.display().to_string();
        self.queue_named(
            "%visit-remote",
            vec![name.into(), anyway.into(), ask.into()],
        );
        Ok(())
    }

    /// The buffer that visits `path`, reading the file if no buffer does
    /// yet, without showing it. Also returns something to tell the user
    /// about a file just read, if there is anything. The hooks that choose
    /// the buffer's mode run when it is first shown.
    ///
    /// A file that is not text is not read, and one above the size of the
    /// `large-file-threshold` option only if `anyway`: reading happens in
    /// one go and would hold the editor up, for nothing in the first case.
    pub(crate) fn visit_file(
        &mut self,
        path: &Path,
        anyway: bool,
    ) -> CmdResult<(BufferId, Option<&'static str>)> {
        if file_system::is_remote(path) {
            return Err(CmdError::msg(format!(
                "{} is on another host, and is visited with find-file",
                path.display()
            )));
        }
        let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if let Some(id) = self.buffer_visiting(&path) {
            return Ok((id, None));
        }
        match fetch(&path, anyway, self.large_file_limit()).map_err(CmdError::msg)? {
            Fetched::Directory(path) => Err(CmdError::msg(format!(
                "{} is a directory",
                abbreviate_path(&path)
            ))),
            Fetched::Large(path, size) => Err(CmdError::msg(format!(
                "{} is {}, above large-file-threshold",
                abbreviate_path(&path),
                format_size(size)
            ))),
            file @ Fetched::File { .. } => Ok(self.adopt(file, false)),
        }
    }

    /// Makes a buffer of a file that was read, unless one visits it
    /// already, without showing it. Also returns something to tell the
    /// user about the file, if there is anything.
    fn adopt(&mut self, file: Fetched, secret: bool) -> (BufferId, Option<&'static str>) {
        let Fetched::File {
            path,
            text,
            lossy,
            is_new,
            modified,
            hash,
        } = file
        else {
            unreachable!("only a file that was read becomes a buffer");
        };
        if let Some(id) = self.buffer_visiting(&path) {
            return (id, None);
        }
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut buffer = Buffer::with_text(name, text);
        if secret {
            // A secret is marked as one before anything can look at it,
            // and its name is in no list of files that were visited.
            buffer
                .locals
                .insert(BUFFER_SECRET.to_owned(), Value::Bool(true));
        } else {
            // Text that is not what the file holds has no history of the
            // file.
            if !lossy && let Some(journal) = self.undo_journal_path(&path, None) {
                buffer.keep_undo_journal(journal, hash);
            }
            self.history.visit(&path);
            self.note_project(&path);
        }
        buffer.disk_mtime = modified;
        buffer.file = Some(path);
        buffer.read_only = lossy;
        buffer.needs_file_hook = true;
        let id = self.add_buffer(buffer);
        let note = if lossy {
            Some("File is not valid UTF-8; opened read-only with replacement characters")
        } else if is_new {
            Some("(New file)")
        } else {
            None
        };
        (id, note)
    }

    /// Whether a file is one of those that the keys stand for. A key with
    /// a slash that starts with neither a dot nor a slash is a media
    /// type, which the start of the file has to say, and any other the
    /// end of a name.
    fn keys_take(keys: &[String], path: &Path) -> bool {
        let name = path.to_string_lossy();
        let (types, suffixes): (Vec<_>, Vec<_>) = keys
            .iter()
            .partition(|key| key.contains('/') && !key.starts_with(['.', '/']));
        suffixes.iter().any(|suffix| name.ends_with(suffix.as_str()))
            // The file is looked at only if a type is asked about.
            || (!types.is_empty()
                && file_type(path)
                    .ok()
                    .and_then(|found| found.mime)
                    .is_some_and(|mime| types.iter().any(|key| key.as_str() == mime)))
    }

    /// Whether Scheme reads and writes a file: see `define-file-handler`.
    /// A file on another host is not one of them.
    pub(crate) fn file_has_handler(&self, path: &Path) -> bool {
        self.has_script_host()
            && !file_system::is_remote(path)
            && Self::keys_take(&self.file_handler_keys, path)
    }

    /// Whether visiting a file is left to Scheme, which reads it with a
    /// handler or shows it with a viewer: see `define-file-viewer`. A
    /// viewer shows a file that is there: a name with no file yet is a
    /// new file, whatever it ends in.
    pub(crate) fn file_is_handled(&self, path: &Path) -> bool {
        self.file_has_handler(path)
            || (self.has_script_host()
                && !file_system::is_remote(path)
                && file_system::metadata(path).is_ok_and(|meta| meta.is_file())
                && Self::keys_take(&self.file_viewer_keys, path))
    }

    /// Sets the keys of the files that Scheme reads and writes, and of
    /// those that it shows: media types and the ends of names.
    pub fn set_file_handler_keys(&mut self, handlers: Vec<String>, viewers: Vec<String>) {
        self.file_handler_keys = handlers;
        self.file_viewer_keys = viewers;
    }

    /// Makes a buffer that visits `path` hold `text`, which a file handler
    /// made of the file: a new buffer, or the one that visits the file,
    /// which is then as after reading its file again. With `secret`, a new
    /// buffer is a secret one from the start. Returns the buffer.
    pub fn adopt_text(&mut self, path: &Path, text: &str, secret: bool) -> BufferId {
        let modified = modified_time(path);
        if let Some(id) = self.buffer_visiting(path) {
            self.reverted(id, Text::from(text), false, modified);
            return id;
        }
        let file = Fetched::File {
            path: path.to_owned(),
            text: Text::from(text),
            lossy: false,
            is_new: modified.is_none(),
            modified,
            hash: None,
        };
        self.adopt(file, secret).0
    }

    /// Notes that a file handler wrote a buffer to `path`, as it was when
    /// its text had the tick `tick`: what [`Editor::write_buffer_now`]
    /// does after it has written.
    pub fn mark_written(&mut self, id: BufferId, path: &Path, tick: u64) {
        let modified = modified_time(path);
        self.written(id, path.to_owned(), modified, Some(tick), None);
    }

    pub(crate) fn buffer_visiting(&self, path: &Path) -> Option<BufferId> {
        self.buffer_ids()
            .find(|id| self.buffers[*id].file.as_deref() == Some(path))
    }

    /// Saves the current buffer to `path` and makes it the buffer's file.
    pub fn write_buffer(&mut self, path: &Path) -> CmdResult {
        self.save_to(path, false)
    }

    /// Saves the current buffer to `path` and kills it once it is written.
    pub fn write_buffer_and_kill(&mut self, path: &Path) -> CmdResult {
        self.save_to(path, true)
    }

    fn save_to(&mut self, path: &Path, kill: bool) -> CmdResult {
        // With functions on the hook that runs before saving, Scheme runs
        // them and then asks for the write. They may wait for something, so
        // the buffer is named: another may be current by then.
        // So does writing to another host, which takes a while.
        let remote = file_system::is_remote(path);
        if remote && !self.has_script_host() {
            return Err(CmdError::msg(
                "Files on other hosts are not written without Scheme",
            ));
        }
        if self.file_has_handler(path) {
            let name = self.buffer().name.as_str().into();
            let path = path.display().to_string().into();
            self.queue_named("%save-handled", vec![name, path, kill.into()]);
            return Ok(());
        }
        if (remote || self.hook_active("before-save-hook")) && self.has_script_host() {
            let name = self.buffer().name.as_str().into();
            let path = path.display().to_string().into();
            self.queue_named("%save-buffer", vec![name, path, kill.into()]);
            return Ok(());
        }
        self.write_buffer_now(path)?;
        if kill {
            let id = self.window().buffer;
            self.kill_buffer(id);
        }
        Ok(())
    }

    /// Writes the current buffer to `path`, without the hook that runs
    /// before saving. A file on another host is not written this way but
    /// with [`Editor::send_buffer_promise`].
    pub fn write_buffer_now(&mut self, path: &Path) -> CmdResult {
        if file_system::is_remote(path) {
            return Err(CmdError::msg(format!(
                "{} is on another host, and is written in the background by save-buffer and write-file",
                path.display()
            )));
        }
        let unformatted = self.format_before_save();
        write_atomically(path, self.text()).map_err(|error| {
            CmdError::msg(format!("Cannot write {}: {error}", abbreviate_path(path)))
        })?;
        let path = file_system::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let modified = modified_time(&path);
        let id = self.window().buffer;
        self.written(id, path, modified, None, unformatted);
        Ok(())
    }

    /// Notes that a buffer has been written to a file, which is its file
    /// from now on. With the state of the buffer that was written, if
    /// that was a while ago: a buffer that has changed since is not saved.
    fn written(
        &mut self,
        id: BufferId,
        path: PathBuf,
        modified: Option<SystemTime>,
        tick: Option<u64>,
        unformatted: Option<String>,
    ) {
        let shown = abbreviate_path(&path);
        let renamed = self.buffers[id].file.as_deref() != Some(&path);
        if renamed {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| shown.clone());
            // Clear the old name first so that it does not count as taken.
            let old = std::mem::take(&mut self.buffers[id].name);
            let unique = self.free_buffer_name(&name);
            self.buffers[id].name = unique.clone();
            if unique != old {
                self.run_hook(
                    "rename-buffer-hook",
                    vec![Value::str(old), Value::str(unique)],
                );
            }
        }
        self.remove_auto_save(&path);
        let point = self.point();
        let journal = self.undo_journal_path(&path, Some(id));
        let buffer = &mut self.buffers[id];
        // A buffer that gets a file, or another one, gets the journal of
        // that file: before the state is marked as saved, which the
        // journal has to hear of.
        if let Some(journal) = journal
            && !buffer.read_only
        {
            buffer.keep_undo_journal(journal, None);
        }
        let current = tick.is_none_or(|tick| tick == buffer.tick());
        if tick.is_none() {
            // What a formatter or a hook changed just now is part of what
            // was written.
            buffer.commit_edits(point);
        }
        buffer.disk_mtime = modified;
        buffer.file = Some(path);
        if current {
            buffer.auto_saved_tick = None;
            buffer.mark_saved();
        }
        match (unformatted, current) {
            (Some(problem), _) => self.message(format!("Wrote {shown}, not formatted: {problem}")),
            (None, true) => self.message(format!("Wrote {shown}")),
            (None, false) => self.message(format!(
                "Wrote {shown} as it was; the buffer has changed since"
            )),
        }
        self.lsp_did_save(id);
        // The hook runs later, when another buffer may be current.
        if self.hook_active("after-save-hook") {
            let name = self.buffers[id].name.as_str().into();
            self.queue_named("%run-hook-in", vec![name, Value::sym("after-save-hook")]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expands_only_as_a_whole_component() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
        let base = Path::new("/base");
        assert_eq!(expand_path("~", base), home);
        assert_eq!(expand_path("~/a/b", base), home.join("a/b"));
        assert_eq!(expand_path("/tmp/~x", base), PathBuf::from("/tmp/~x"));
        assert_eq!(
            expand_path("sub/file", base),
            PathBuf::from("/base/sub/file")
        );
        assert_eq!(expand_path("", base), PathBuf::from("/base/"));
        assert_eq!(abbreviate_path(&home.join("a")), "~/a");
        assert_eq!(abbreviate_path(&home), "~");
        assert_eq!(abbreviate_path(Path::new("/etc/hosts")), "/etc/hosts");
    }

    /// Lets the threads in the background finish what `done` waits for.
    fn settle(ed: &mut Editor, done: impl Fn(&Editor) -> bool) {
        let start = Instant::now();
        while !done(ed) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "nothing happened"
            );
            std::thread::sleep(Duration::from_millis(2));
            ed.file_jobs_poll();
        }
    }

    #[test]
    fn a_remote_file_that_another_program_changed_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = fs::canonicalize(dir.path()).unwrap().join("shared.txt");
        fs::write(&path, "first").unwrap();
        let name = PathBuf::from(format!("/sftp-test::{}", path.display()));
        let change = |text: &str, seconds: u64| {
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() + Duration::from_secs(seconds))
                .unwrap();
        };

        let mut ed = Editor::new(80, 10);
        let (id, _) = ed.adopt(fetch(&name, false, None).unwrap(), false);
        let known = ed.buffers[id].disk_mtime;
        assert!(known.is_some());

        // Nothing has changed: nothing is read.
        ed.reread(id, name.clone(), Some(known));
        settle(&mut ed, |ed| ed.file_jobs.rereading.is_empty());
        assert_eq!(ed.buffers[id].text().to_string(), "first");
        assert_eq!(ed.buffers[id].disk_mtime, known);

        change("second", 5);
        ed.reread(id, name.clone(), Some(known));
        settle(&mut ed, |ed| ed.file_jobs.rereading.is_empty());
        assert_eq!(ed.buffers[id].text().to_string(), "second");
        assert_ne!(ed.buffers[id].disk_mtime, known);
        assert!(!ed.buffers[id].is_modified());

        // A buffer with changes of its own keeps them.
        let known = ed.buffers[id].disk_mtime;
        change("third", 10);
        ed.reread(id, name.clone(), Some(known));
        ed.buffers[id].insert(0, "mine ").unwrap();
        settle(&mut ed, |ed| ed.file_jobs.rereading.is_empty());
        assert_eq!(ed.buffers[id].text().to_string(), "mine second");

        // A file that is gone, or a host, is no reason to say anything.
        fs::remove_file(&path).unwrap();
        ed.reread(id, name, Some(known));
        settle(&mut ed, |ed| ed.file_jobs.rereading.is_empty());
        assert_eq!(ed.buffers[id].text().to_string(), "mine second");
    }

    #[test]
    fn what_is_typed_over_is_dropped() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
        let base = Path::new("/base");
        let typed = |path| expand_typed_path(path, base);
        assert_eq!(typed("sub/file"), Path::new("/base/sub/file"));
        assert_eq!(typed("~/src//etc/hosts"), Path::new("/etc/hosts"));
        assert_eq!(typed("~/src//ssh:evo:/etc"), Path::new("/ssh:evo:/etc"));
        assert_eq!(typed("/a//b//c"), Path::new("/c"));
        assert_eq!(typed("/etc/~/notes"), home.join("notes"));
        assert_eq!(typed("/ssh:evo:/etc/~"), home);
        assert_eq!(typed("/tmp/~x/y"), Path::new("/tmp/~x/y"));
        // The home directory of the host is not that of this machine.
        assert_eq!(typed("/ssh:evo:~/src"), Path::new("/ssh:evo:~/src"));
        assert_eq!(typed("/a//~/b"), home.join("b"));
        assert_eq!(typed("/a/~//b"), Path::new("/b"));
    }
}

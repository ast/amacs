//! Bytes to and from other programs through pipes: what is read of a
//! selection or a drop, and what is written of ours to a program that
//! pastes it.
//!
//! The other program reads and writes when it likes, or never. So the
//! pipes are sources of the event loop, which takes and gives what can be
//! taken and given without waiting, and no thread is made for them. A
//! transfer that has stood still for [`IDLE`] is given up, and no more
//! than [`WRITERS`] are written at a time, so that a program that asks
//! and does not read cannot make the window hold more and more.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken,
};

/// How long a transfer may stand still before it is given up.
pub const IDLE: Duration = Duration::from_secs(5);

/// How many pipes are written to at a time: when one more is asked for,
/// the oldest is given up.
pub const WRITERS: usize = 16;

/// How much is read or written at a time, and how many times in a row
/// before the event loop gets to look at its other sources.
const CHUNK: usize = 64 * 1024;
const CHUNKS: usize = 16;

/// What is written to a pipe: a text that others hold too, of which no
/// copy is made for each program that asks for it, or bytes of its own.
pub enum Bytes {
    Text(Arc<str>),
    Owned(Vec<u8>),
}

impl Bytes {
    fn as_slice(&self) -> &[u8] {
        match self {
            Bytes::Text(text) => text.as_bytes(),
            Bytes::Owned(bytes) => bytes,
        }
    }
}

/// Which transfer, to give it up by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Id(u64);

/// What is done with what was read: the bytes, or `None` if they could
/// not be read, were more than was asked for, or did not come in time.
pub type Done<A> = Box<dyn FnOnce(&mut A, Option<Vec<u8>>)>;

struct Transfer<A> {
    id: Id,
    token: RegistrationToken,
    /// When it last took or gave bytes.
    moved: Instant,
    /// What a reading ends with; a writing has none.
    done: Option<Done<A>>,
    writes: bool,
}

/// The transfers that are under way, for an event loop whose state is `A`.
pub struct Transfers<A: 'static> {
    handle: LoopHandle<'static, A>,
    /// Where these are in the state of the loop.
    of: fn(&mut A) -> &mut Transfers<A>,
    idle: Duration,
    next: u64,
    running: Vec<Transfer<A>>,
}

/// What a step of a transfer came to.
enum Step {
    /// More can be done at once.
    More,
    /// The pipe has nothing now, or takes nothing now.
    Wait,
    /// It is over, well or not.
    End(bool),
}

impl<A: 'static> Transfers<A> {
    pub fn new(handle: LoopHandle<'static, A>, of: fn(&mut A) -> &mut Transfers<A>) -> Self {
        Self {
            handle,
            of,
            idle: IDLE,
            next: 0,
            running: Vec::new(),
        }
    }

    /// The same with another time that a transfer may stand still.
    #[must_use]
    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    /// How many transfers are under way.
    pub fn len(&self) -> usize {
        self.running.len()
    }

    pub fn is_empty(&self) -> bool {
        self.running.is_empty()
    }

    /// Reads a pipe to its end, `limit` bytes at most, and then calls
    /// `done`. If the reading cannot begin, `done` comes back uncalled.
    pub fn read(&mut self, pipe: OwnedFd, limit: usize, done: Done<A>) -> Result<Id, Done<A>> {
        if rustix::io::ioctl_fionbio(&pipe, true).is_err() {
            return Err(done);
        }
        let (id, of) = (Id(self.next), self.of);
        let mut bytes = Vec::new();
        let mut chunk = vec![0; CHUNK];
        let source = Generic::new(File::from(pipe), Interest::READ, Mode::Level);
        let inserted = self.handle.insert_source(source, move |_, file, app| {
            let mut pipe: &File = file;
            let mut moved = false;
            for _ in 0..CHUNKS {
                let step = match pipe.read(&mut chunk) {
                    Ok(0) => Step::End(true),
                    Ok(count) => {
                        bytes.extend_from_slice(&chunk[..count]);
                        moved = true;
                        if bytes.len() > limit {
                            Step::End(false)
                        } else {
                            Step::More
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => Step::More,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => Step::Wait,
                    Err(_) => Step::End(false),
                };
                match step {
                    Step::More => {}
                    Step::Wait => break,
                    Step::End(well) => {
                        let done = of(app).ended(id);
                        let read = well.then(|| std::mem::take(&mut bytes));
                        if let Some(done) = done {
                            done(app, read);
                        }
                        return Ok(PostAction::Remove);
                    }
                }
            }
            if moved {
                of(app).moved(id);
            }
            Ok(PostAction::Continue)
        });
        match inserted {
            Ok(token) => {
                self.begun(id, token, Some(done));
                Ok(id)
            }
            Err(_) => Err(done),
        }
    }

    /// Writes bytes to a pipe and closes it. If there are [`WRITERS`]
    /// already, the oldest of them is given up.
    pub fn write(&mut self, pipe: OwnedFd, bytes: Bytes) -> Option<Id> {
        // Nothing to write: the pipe is closed, which says so.
        if bytes.as_slice().is_empty() || rustix::io::ioctl_fionbio(&pipe, true).is_err() {
            return None;
        }
        while self.running.iter().filter(|running| running.writes).count() >= WRITERS {
            let oldest = self.running.iter().find(|running| running.writes)?.id;
            self.cancel(oldest);
        }
        let (id, of) = (Id(self.next), self.of);
        let mut written = 0;
        let source = Generic::new(File::from(pipe), Interest::WRITE, Mode::Level);
        let inserted = self.handle.insert_source(source, move |_, file, app| {
            let mut pipe: &File = file;
            let all = bytes.as_slice();
            let mut moved = false;
            for _ in 0..CHUNKS {
                let end = all.len().min(written + CHUNK);
                let step = match pipe.write(&all[written..end]) {
                    Ok(0) => Step::End(false),
                    Ok(count) => {
                        written += count;
                        moved = true;
                        if written == all.len() {
                            Step::End(true)
                        } else {
                            Step::More
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => Step::More,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => Step::Wait,
                    // The program closed its end, or the like.
                    Err(_) => Step::End(false),
                };
                match step {
                    Step::More => {}
                    Step::Wait => break,
                    Step::End(_) => {
                        of(app).ended(id);
                        return Ok(PostAction::Remove);
                    }
                }
            }
            if moved {
                of(app).moved(id);
            }
            Ok(PostAction::Continue)
        });
        let token = inserted.ok()?;
        self.begun(id, token, None);
        Some(id)
    }

    /// Gives a transfer up: its pipe is closed, and what a reading would
    /// end with is not called.
    pub fn cancel(&mut self, id: Id) {
        if let Some(index) = self.running.iter().position(|running| running.id == id) {
            let transfer = self.running.remove(index);
            self.handle.remove(transfer.token);
        }
    }

    /// Gives up the transfers that have stood still for too long, and
    /// returns what the readings among them end with, to be called with
    /// `None`.
    pub fn take_expired(&mut self, now: Instant) -> Vec<Done<A>> {
        let idle = self.idle;
        let (expired, running) = std::mem::take(&mut self.running)
            .into_iter()
            .partition(|running| now.saturating_duration_since(running.moved) >= idle);
        self.running = running;
        let expired: Vec<Transfer<A>> = expired;
        expired
            .into_iter()
            .filter_map(|transfer| {
                self.handle.remove(transfer.token);
                transfer.done
            })
            .collect()
    }

    fn begun(&mut self, id: Id, token: RegistrationToken, done: Option<Done<A>>) {
        self.next += 1;
        self.running.push(Transfer {
            id,
            token,
            moved: Instant::now(),
            writes: done.is_none(),
            done,
        });
    }

    fn moved(&mut self, id: Id) {
        if let Some(running) = self.running.iter_mut().find(|running| running.id == id) {
            running.moved = Instant::now();
        }
    }

    /// Takes a transfer off the list, whose source the loop removes, and
    /// returns what it ends with.
    fn ended(&mut self, id: Id) -> Option<Done<A>> {
        let index = self.running.iter().position(|running| running.id == id)?;
        self.running.remove(index).done
    }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, PipeWriter};

    use smithay_client_toolkit::reexports::calloop::EventLoop;

    use super::*;

    struct State {
        transfers: Transfers<State>,
        read: Vec<Option<Vec<u8>>>,
    }

    fn state(idle: Duration) -> (EventLoop<'static, State>, State) {
        let event_loop = EventLoop::try_new().expect("an event loop");
        let transfers = Transfers::new(event_loop.handle(), |state: &mut State| {
            &mut state.transfers
        })
        .with_idle(idle);
        let state = State {
            transfers,
            read: Vec::new(),
        };
        (event_loop, state)
    }

    fn turn(event_loop: &mut EventLoop<'static, State>, state: &mut State) {
        for _ in 0..4 {
            event_loop
                .dispatch(Duration::from_millis(20), state)
                .expect("a turn of the loop");
        }
    }

    fn pipe() -> (PipeReader, PipeWriter) {
        std::io::pipe().expect("a pipe")
    }

    fn start_read(state: &mut State, reader: PipeReader, limit: usize) -> Id {
        let done: Done<State> = Box::new(|state, bytes| state.read.push(bytes));
        state
            .transfers
            .read(reader.into(), limit, done)
            .ok()
            .expect("a reading")
    }

    #[test]
    fn what_comes_in_pieces_is_read_to_the_end() {
        let (mut event_loop, mut state) = state(IDLE);
        let (reader, mut writer) = pipe();
        start_read(&mut state, reader, 100);
        writer.write_all(b"one ").expect("written");
        turn(&mut event_loop, &mut state);
        assert!(state.read.is_empty());
        writer.write_all(b"two").expect("written");
        drop(writer);
        turn(&mut event_loop, &mut state);
        assert_eq!(state.read, [Some(b"one two".to_vec())]);
        assert!(state.transfers.is_empty());
    }

    #[test]
    fn more_than_the_limit_is_not_taken() {
        let (mut event_loop, mut state) = state(IDLE);
        let (reader, mut writer) = pipe();
        start_read(&mut state, reader, 5);
        writer.write_all(b"123456").expect("written");
        turn(&mut event_loop, &mut state);
        // Without waiting for the end, which the writer has not made.
        assert_eq!(state.read, [None]);
        assert!(state.transfers.is_empty());
        // Just the limit is taken.
        let (reader, mut writer) = pipe();
        start_read(&mut state, reader, 5);
        writer.write_all(b"12345").expect("written");
        drop(writer);
        turn(&mut event_loop, &mut state);
        assert_eq!(state.read[1], Some(b"12345".to_vec()));
    }

    #[test]
    fn a_program_that_never_writes_is_given_up() {
        let (mut event_loop, mut state) = state(Duration::from_millis(50));
        let (reader, writer) = pipe();
        start_read(&mut state, reader, 100);
        turn(&mut event_loop, &mut state);
        assert!(
            state
                .transfers
                .take_expired(Instant::now() - Duration::from_secs(1))
                .is_empty()
        );
        std::thread::sleep(Duration::from_millis(60));
        let expired = state.transfers.take_expired(Instant::now());
        assert_eq!(expired.len(), 1);
        for done in expired {
            done(&mut state, None);
        }
        assert_eq!(state.read, [None]);
        assert!(state.transfers.is_empty());
        // Its end of the pipe is closed.
        let mut writer = writer;
        turn(&mut event_loop, &mut state);
        assert!(writer.write_all(b"late").is_err());
    }

    #[test]
    fn a_reading_that_is_given_up_ends_with_nothing() {
        let (mut event_loop, mut state) = state(IDLE);
        let (reader, mut writer) = pipe();
        let id = start_read(&mut state, reader, 100);
        writer.write_all(b"old").expect("written");
        turn(&mut event_loop, &mut state);
        state.transfers.cancel(id);
        drop(writer);
        turn(&mut event_loop, &mut state);
        assert!(state.read.is_empty());
        assert!(state.transfers.is_empty());
    }

    #[test]
    fn more_than_a_pipe_holds_is_written_as_it_is_read() {
        let (mut event_loop, mut state) = state(IDLE);
        let (mut reader, writer) = pipe();
        let text: Arc<str> = "0123456789abcdef".repeat(100_000).into();
        state
            .transfers
            .write(writer.into(), Bytes::Text(text.clone()))
            .expect("a writing");
        let mut got = Vec::new();
        let mut chunk = vec![0; 300_000];
        while got.len() < text.len() {
            turn(&mut event_loop, &mut state);
            let count = reader.read(&mut chunk).expect("read");
            assert!(count > 0, "the pipe ended after {} bytes", got.len());
            got.extend_from_slice(&chunk[..count]);
        }
        turn(&mut event_loop, &mut state);
        assert!(got == text.as_bytes());
        assert!(state.transfers.is_empty());
        // And the pipe is closed.
        assert_eq!(reader.read(&mut chunk).expect("read"), 0);
    }

    #[test]
    fn a_program_that_goes_away_ends_the_writing() {
        let (mut event_loop, mut state) = state(IDLE);
        let (reader, writer) = pipe();
        let text: Arc<str> = "x".repeat(1_000_000).into();
        state.transfers.write(writer.into(), Bytes::Text(text));
        turn(&mut event_loop, &mut state);
        assert_eq!(state.transfers.len(), 1);
        drop(reader);
        turn(&mut event_loop, &mut state);
        assert!(state.transfers.is_empty());
        // Nothing to write only closes the pipe.
        let (mut reader, writer) = pipe();
        assert!(
            state
                .transfers
                .write(writer.into(), Bytes::Owned(Vec::new()))
                .is_none()
        );
        assert_eq!(reader.read(&mut [0; 8]).expect("read"), 0);
    }

    #[test]
    fn programs_that_do_not_read_hold_so_many_pipes_and_no_more() {
        let (mut event_loop, mut state) = state(Duration::from_millis(50));
        let text: Arc<str> = "x".repeat(1_000_000).into();
        let mut readers = Vec::new();
        for _ in 0..WRITERS + 3 {
            let (reader, writer) = pipe();
            state
                .transfers
                .write(writer.into(), Bytes::Text(text.clone()));
            readers.push(reader);
        }
        turn(&mut event_loop, &mut state);
        assert_eq!(state.transfers.len(), WRITERS);
        // The oldest were given up: their pipes end before the text does.
        let mut first = Vec::new();
        readers[0].read_to_end(&mut first).expect("read");
        assert!(first.len() < text.len());
        // And the rest are, when nothing reads them in time.
        std::thread::sleep(Duration::from_millis(60));
        assert!(state.transfers.take_expired(Instant::now()).is_empty());
        assert!(state.transfers.is_empty());
    }
}

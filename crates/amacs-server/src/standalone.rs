//! The editor as a single process in the terminal it was started from.

use std::cell::RefCell;
use std::io::IsTerminal;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Instant;

use amacs_proto::{InputEvent, Key};
use amacs_tty::Tty;
use anyhow::{Context, Result, bail};

use crate::{AUTO_SAVE_INTERVAL, Options, save_everything, start_session, wait_time, when_idle};

/// The clipboard of the system that the terminal is a window of, which
/// the terminal sets when it is sent what to: what the editor asks is
/// kept here until the terminal is written to next. The newest for the
/// clipboard and for the primary selection, each `None` to hold nothing.
#[derive(Clone, Default)]
struct TerminalClipboard(Rc<RefCell<[Option<Option<String>>; 2]>>);

impl TerminalClipboard {
    fn ask(&self, primary: bool, text: Option<&str>) {
        self.0.borrow_mut()[usize::from(primary)] = Some(text.map(str::to_owned));
    }

    /// Sends the terminal what was asked since the last time.
    fn send(&self, tty: &mut Tty) -> std::io::Result<()> {
        let asked = std::mem::take(&mut *self.0.borrow_mut());
        for (primary, text) in [false, true].into_iter().zip(asked) {
            if let Some(text) = text {
                tty.set_selection(primary, text.as_deref())?;
            }
        }
        Ok(())
    }
}

impl amacs_core::Clipboard for TerminalClipboard {
    fn set(&mut self, text: &str) {
        self.ask(false, Some(text));
    }

    fn clear(&mut self) {
        self.ask(false, None);
    }

    fn set_primary(&mut self, text: &str) {
        self.ask(true, Some(text));
    }
}

enum Event {
    Input(std::io::Result<InputEvent>),
    /// A worker thread of the editor has results.
    Wake,
}

pub fn run(options: &Options) -> Result<ExitCode> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("standard input and output must be a terminal (or use --batch or --daemon)");
    }

    let mut tty = Tty::new().context("cannot set up the terminal")?;
    let (cols, rows) = tty.size().context("cannot read the terminal size")?;
    let mut session = start_session(options, cols, rows)?;
    let clipboard = TerminalClipboard::default();
    if amacs_tty::takes_selections() {
        session
            .editor_mut()
            .set_clipboard(Box::new(clipboard.clone()));
    }

    // Input is read on its own thread so that C-g can interrupt Scheme code
    // that the main thread is busy running.
    let (sender, events) = mpsc::channel();
    let interrupt = session.interrupt_handle();
    let waker: amacs_core::Waker = {
        let sender = sender.clone();
        std::sync::Arc::new(move || {
            let _ = sender.send(Event::Wake);
        })
    };
    session.editor_mut().set_waker(waker.clone());
    // What ssh and its like ask is answered in this terminal from now on.
    let askpass = crate::askpass::start(waker);
    if let Err(why) = &askpass {
        session
            .editor_mut()
            .log(&format!("Programs cannot ask for passwords: {why}"));
    }
    std::thread::spawn(move || {
        loop {
            let event = amacs_tty::read_event();
            if matches!(&event, Ok(InputEvent::Key(key)) if *key == Key::ctrl('g')) {
                interrupt.interrupt();
            }
            let failed = event.is_err();
            if sender.send(Event::Input(event)).is_err() || failed {
                break;
            }
        }
    });

    let mut last_auto_save = Instant::now();
    let mut last_input = Instant::now();
    while !session.should_exit() {
        tty.apply(&session.redisplay())?;
        clipboard.send(&mut tty)?;
        let mut next = match events.recv_timeout(wait_time(&session)) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => {
                if when_idle(&mut session, last_input.elapsed()) {
                    last_auto_save = Instant::now();
                }
                Some(Event::Wake)
            }
            Err(RecvTimeoutError::Disconnected) => bail!("the input thread stopped"),
        };
        // Handle everything that has already arrived before drawing again.
        while let Some(event) = next {
            match event {
                Event::Wake => session.poll(),
                Event::Input(event) => {
                    last_input = Instant::now();
                    let event = match event.context("cannot read from the terminal")? {
                        // Terminals report a resize once per step of a drag.
                        // Trust the current size rather than replaying each.
                        InputEvent::Resize { .. } => {
                            let (cols, rows) = tty.size()?;
                            InputEvent::Resize {
                                cols,
                                rows,
                                cell: None,
                            }
                        }
                        other => other,
                    };
                    session.handle_event(event);
                }
            }
            next = if session.should_exit() {
                None
            } else {
                events.try_recv().ok()
            };
        }
        if last_auto_save.elapsed() >= AUTO_SAVE_INTERVAL {
            save_everything(&mut session, false);
            last_auto_save = Instant::now();
        }
    }
    session.editor_mut().save_state();
    Ok(ExitCode::SUCCESS)
}

//! Scroll's terminal: a shell on a PTY, emulated by `alacritty_terminal`.
//! No GPUI: the app renders a [`Screen`] snapshot and sends bytes back
//! (encoded by [`keys`]).

pub mod keys;
mod screen;

use std::{
    borrow::Cow,
    collections::HashMap,
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::Scroll,
    sync::FairMutex,
    term::{Config, TermMode, test::TermSize},
    tty,
};

pub use screen::{Cell, CursorStyle, Paint, Screen};

/// What the terminal tells its view.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// New content: take a fresh [`Screen`]. Sent once until the next
    /// [`Terminal::screen`], however much output arrives in between.
    Wakeup,
    /// The shell set the title (`None`: back to the default).
    Title(Option<String>),
    Bell,
    /// A program asked to copy this text (OSC 52).
    Copy(String),
    /// The shell exited.
    Exited(Option<i32>),
}

/// The grid's size in cells, and one cell's size in pixels (programs may ask).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub lines: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Size {
    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.lines.max(1),
            num_cols: self.columns.max(2),
            cell_width: self.cell_width.max(1),
            cell_height: self.cell_height.max(1),
        }
    }

    fn grid(self) -> TermSize {
        TermSize::new(self.columns.max(2) as usize, self.lines.max(1) as usize)
    }
}

#[derive(Clone)]
struct Listener {
    tx: async_channel::Sender<TerminalEvent>,
    /// A wakeup is queued and no screen has been taken since.
    woken: Arc<AtomicBool>,
    pty: Arc<FairMutex<Option<EventLoopSender>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let event = match event {
            Event::Wakeup => {
                if self.woken.swap(true, Ordering::AcqRel) {
                    return;
                }
                TerminalEvent::Wakeup
            }
            Event::Title(title) => TerminalEvent::Title(Some(title)),
            Event::ResetTitle => TerminalEvent::Title(None),
            Event::Bell => TerminalEvent::Bell,
            Event::ClipboardStore(_, text) => TerminalEvent::Copy(text),
            Event::ChildExit(status) => TerminalEvent::Exited(status.code()),
            // Replies the emulator owes the program (device status, ...).
            Event::PtyWrite(text) => {
                if let Some(pty) = &*self.pty.lock() {
                    let _ = pty.send(Msg::Input(Cow::Owned(text.into_bytes())));
                }
                return;
            }
            _ => return,
        };
        let _ = self.tx.try_send(event);
    }
}

/// One shell session. Dropping it hangs the shell up.
pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: EventLoopSender,
    woken: Arc<AtomicBool>,
    size: Size,
}

impl Terminal {
    /// Starts the user's shell (`$SHELL`, else their login shell) in `cwd`.
    pub fn spawn(
        cwd: &Path,
        size: Size,
    ) -> io::Result<(Self, async_channel::Receiver<TerminalEvent>)> {
        let (tx, rx) = async_channel::unbounded();
        let woken = Arc::new(AtomicBool::new(false));
        let pty_slot = Arc::new(FairMutex::new(None));
        let listener = Listener {
            tx,
            woken: woken.clone(),
            pty: pty_slot.clone(),
        };

        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(
            config,
            &size.grid(),
            listener.clone(),
        )));

        let env = HashMap::from([
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("COLORTERM".to_string(), "truecolor".to_string()),
            ("TERM_PROGRAM".to_string(), "scroll".to_string()),
        ]);
        let options = tty::Options {
            working_directory: Some(cwd.to_path_buf()),
            env,
            ..Default::default()
        };
        let pty = tty::new(&options, size.window(), 0)?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let sender = event_loop.channel();
        *pty_slot.lock() = Some(sender.clone());
        event_loop.spawn();

        Ok((
            Self {
                term,
                pty: sender,
                woken,
                size,
            },
            rx,
        ))
    }

    /// Sends bytes to the shell, as typed. Typing brings the view back to
    /// the live screen.
    pub fn input(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.scroll_to_bottom();
        let _ = self.pty.send(Msg::Input(bytes.into()));
    }

    /// Pastes text: bracketed when the program asked for it, so a shell
    /// does not run pasted lines one by one.
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let bytes = if bracketed {
            // A paste must not end the bracket early.
            let clean = text.replace("\x1b[201~", "");
            format!("\x1b[200~{clean}\x1b[201~").into_bytes()
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        };
        self.input(bytes);
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.lock().resize(size.grid());
        let _ = self.pty.send(Msg::Resize(size.window()));
    }

    /// Moves the view `lines` into history (positive) or back toward the
    /// live screen (negative).
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    /// Modes the key encoder needs.
    pub fn modes(&self) -> keys::Modes {
        let mode = *self.term.lock().mode();
        keys::Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
        }
    }

    /// What to draw now.
    pub fn screen(&self) -> Screen {
        self.woken.store(false, Ordering::Release);
        Screen::of(&self.term.lock())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.pty.send(Msg::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_for(
        terminal: &Terminal,
        events: &async_channel::Receiver<TerminalEvent>,
        needle: &str,
    ) -> Screen {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let screen = terminal.screen();
            if screen.text().contains(needle) {
                return screen;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {needle:?} in:\n{}",
                screen.text()
            );
            while events.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_shell_runs_what_is_typed_and_shows_its_output() {
        let size = Size {
            columns: 80,
            lines: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let dir = std::env::temp_dir();
        let (terminal, events) = Terminal::spawn(&dir, size).unwrap();
        terminal.input(b"echo sc$((40+2))roll\r".as_slice());
        let screen = wait_for(&terminal, &events, "sc42roll");
        assert_eq!(screen.lines.len(), 24);
        assert!(screen.lines.iter().all(|l| l.len() == 80));
    }

    #[test]
    fn exiting_the_shell_is_reported() {
        let size = Size {
            columns: 40,
            lines: 10,
            cell_width: 8,
            cell_height: 16,
        };
        let (terminal, events) = Terminal::spawn(&std::env::temp_dir(), size).unwrap();
        terminal.input(b"exit 3\r".as_slice());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match events.try_recv() {
                Ok(TerminalEvent::Exited(code)) => {
                    assert_eq!(code, Some(3));
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    assert!(Instant::now() < deadline, "no exit event");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
}

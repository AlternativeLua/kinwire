//! A program in a pseudo-terminal. Reading, writing and waiting each have a thread, so nothing it does holds up the window.

use super::paint;
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{ClipboardType, Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use anyhow::{Context as _, Result, ensure};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Of the agent that may have started this window, and not for those it starts.
pub const NOT_PASSED_ON: [&str; 6] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_PID",
    crate::providers::LOGIN,
];

/// What to run, and where.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub folder: PathBuf,
    /// The person's own, where the window was opened without it.
    pub path: Option<String>,
}

pub enum Event {
    /// The screen changed. Not sent again until `Pty::seen`.
    Output,
    Title(String),
    /// It wants the person.
    Bell,
    Copy(String),
    Ended {
        failed: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Grid {
    pub columns: usize,
    pub lines: usize,
    /// In pixels, for programs that ask.
    pub cell: (u16, u16),
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

impl From<Grid> for PtySize {
    fn from(grid: Grid) -> Self {
        let (rows, cols) = (grid.lines as u16, grid.columns as u16);
        let (wide, high) = (cols.saturating_mul(grid.cell.0), rows.saturating_mul(grid.cell.1));
        PtySize { rows, cols, pixel_width: wide, pixel_height: high }
    }
}

/// Answers what programs ask the terminal itself. Called while the terminal is locked.
#[derive(Clone)]
pub struct Listener {
    input: mpsc::Sender<Vec<u8>>,
    events: UnboundedSender<Event>,
    grid: Arc<Mutex<Grid>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let answer = match event {
            TermEvent::PtyWrite(text) => text,
            TermEvent::ColorRequest(index, format) => format(paint::answer(index)),
            TermEvent::TextAreaSizeRequest(format) => {
                let grid = *self.grid.lock().unwrap_or_else(|e| e.into_inner());
                format(WindowSize {
                    num_lines: grid.lines as u16,
                    num_cols: grid.columns as u16,
                    cell_width: grid.cell.0,
                    cell_height: grid.cell.1,
                })
            }
            other => {
                let event = match other {
                    TermEvent::ClipboardStore(ClipboardType::Clipboard, text) => Event::Copy(text),
                    TermEvent::Title(title) => Event::Title(title),
                    TermEvent::ResetTitle => Event::Title(String::new()),
                    TermEvent::Bell => Event::Bell,
                    _ => return,
                };
                let _ = self.events.send(event);
                return;
            }
        };
        let _ = self.input.send(answer.into_bytes());
    }
}

pub struct Pty {
    pub term: Arc<FairMutex<Term<Listener>>>,
    grid: Arc<Mutex<Grid>>,
    input: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    child: Option<u32>,
    ended: Arc<AtomicBool>,
    unseen: Arc<AtomicBool>,
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new().name(format!("session-{name}")).spawn(run)?;
    Ok(())
}

impl Pty {
    /// Takes a few milliseconds, so not on the thread that draws.
    pub fn start(launch: &Launch, size: Grid) -> Result<(Self, UnboundedReceiver<Event>)> {
        ensure!(launch.folder.is_dir(), "the folder {} is not there any more", launch.folder.display());
        let pair = native_pty_system().openpty(size.into())?;
        let mut command = CommandBuilder::new(&launch.program);
        command.args(&launch.args);
        command.cwd(&launch.folder);
        for name in NOT_PASSED_ON {
            command.env_remove(name);
        }
        for (name, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "Kinwire")] {
            command.env(name, value);
        }
        let path = launch.path.as_ref().map(std::ffi::OsString::from).or_else(|| std::env::var_os("PATH"));
        let own = std::env::current_exe().ok();
        if let Some(path) = crate::gui::chat::with_own(path.unwrap_or_default(), own.as_deref()) {
            command.env("PATH", path);
        }
        // Opened from the desktop there is no language, and programs then avoid UTF-8.
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|name| command.get_env(name).is_none()) {
            command.env("LANG", "en_US.UTF-8");
        }
        let mut child =
            pair.slave.spawn_command(command).with_context(|| format!("cannot start {}", launch.program.display()))?;
        drop(pair.slave);
        let (mut output, mut keyboard) = (pair.master.try_clone_reader()?, pair.master.take_writer()?);
        let (killer, id) = (child.clone_killer(), child.process_id());
        let (input, typed) = mpsc::channel::<Vec<u8>>();
        let (events, received) = unbounded_channel();
        let grid = Arc::new(Mutex::new(size));
        let listener = Listener { input: input.clone(), events: events.clone(), grid: grid.clone() };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, listener)));
        let (ended, unseen) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        thread("write", move || {
            for bytes in typed {
                if keyboard.write_all(&bytes).and_then(|()| keyboard.flush()).is_err() {
                    break;
                }
            }
        })?;
        let (screen, told, news) = (term.clone(), unseen.clone(), events.clone());
        let (chunks, waiting) = mpsc::sync_channel::<Vec<u8>>(8);
        thread("read", move || {
            let mut buffer = vec![0; 32 * 1024];
            while let Ok(length @ 1..) = output.read(&mut buffer) {
                if chunks.send(buffer[..length].to_vec()).is_err() {
                    break;
                }
            }
        })?;
        thread("parse", move || {
            let changed = || {
                if !told.swap(true, Ordering::AcqRel) {
                    let _ = news.send(Event::Output);
                }
            };
            let mut parser: Processor = Processor::new();
            loop {
                // A program can hold a half-drawn picture back, but only for a moment.
                let next = match parser.sync_timeout().sync_timeout() {
                    Some(until) => waiting.recv_timeout(until.saturating_duration_since(std::time::Instant::now())),
                    None => waiting.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                };
                match next {
                    Ok(bytes) => {
                        parser.advance(&mut *screen.lock(), &bytes);
                        if parser.sync_bytes_count() < bytes.len() {
                            changed();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        parser.stop_sync(&mut *screen.lock());
                        changed();
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            parser.stop_sync(&mut *screen.lock());
            changed();
        })?;
        let over = ended.clone();
        thread("wait", move || {
            // From 128 up, it was told to stop.
            let failed = child.wait().is_ok_and(|s| s.signal().is_none() && (1..128).contains(&s.exit_code()));
            over.store(true, Ordering::Release);
            let _ = events.send(Event::Ended { failed });
        })?;
        Ok((Self { term, grid, input, master: pair.master, killer, child: id, ended, unseen }, received))
    }

    /// Before the screen is read, so that what comes after is announced again.
    pub fn seen(&self) {
        self.unseen.store(false, Ordering::Release);
    }

    /// Whether something else than the program itself has the keyboard, such as a command that a shell runs.
    pub fn is_busy(&self) -> bool {
        let front = self.master.process_group_leader().and_then(|id| u32::try_from(id).ok());
        front.is_some() && front != self.child
    }

    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
    }

    pub fn resize(&self, size: Grid) {
        if std::mem::replace(&mut *self.grid.lock().unwrap_or_else(|e| e.into_inner()), size) != size {
            self.term.lock().resize(size);
            let _ = self.master.resize(size.into());
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if !self.ended.load(Ordering::Acquire) {
            let _ = self.killer.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point};
    use std::time::Duration;

    const SIZE: Grid = Grid { columns: 40, lines: 6, cell: (8, 18) };

    fn start(script: &str) -> (Pty, UnboundedReceiver<Event>) {
        let args = vec!["-c".into(), script.into()];
        let launch = Launch { program: "/bin/sh".into(), args, folder: std::env::temp_dir(), path: None };
        Pty::start(&launch, SIZE).unwrap()
    }

    fn wait_for(pty: &Pty, text: &str) {
        let screen = || {
            let term = pty.term.lock();
            term.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(5), Column(39)))
        };
        for _ in 0..500 {
            if screen().contains(text) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{text:?} never came:\n{}", screen());
    }

    fn failed(events: &mut UnboundedReceiver<Event>) -> bool {
        loop {
            if let Event::Ended { failed } = events.blocking_recv().unwrap() {
                return failed;
            }
        }
    }

    #[test]
    fn a_program_reads_and_learns_its_size() {
        let (pty, mut events) = start("read line; echo \"got $line\"; read again; stty size");
        pty.send("héllo\r");
        wait_for(&pty, "got héllo");
        pty.resize(Grid { columns: 50, ..SIZE });
        pty.send("\r");
        wait_for(&pty, "6 50");
        assert!(!failed(&mut events));
        assert!(failed(&mut start("exit 3").1) && !failed(&mut start("exit 130").1));
    }

    #[test]
    fn closing_it_ends_the_program_and_a_title_is_told() {
        let (pty, mut events) = start("printf '\\033]0;busy\\007up'; sleep 60");
        wait_for(&pty, "up");
        drop(pty);
        let mut title = String::new();
        loop {
            match events.blocking_recv().unwrap() {
                Event::Title(now) => title = now,
                Event::Ended { .. } => break,
                _ => {}
            }
        }
        assert_eq!(title, "busy");
    }

    #[test]
    fn a_session_does_not_think_it_runs_in_the_agent_that_opened_the_window() {
        // SAFETY: the other tests do not read this name.
        unsafe { std::env::set_var("CLAUDECODE", "1") };
        let (pty, _events) = start("echo \"[$CLAUDECODE] $TERM_PROGRAM\"; sleep 5");
        wait_for(&pty, "[] Kinwire");
    }
}

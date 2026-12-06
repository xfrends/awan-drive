//! What every terminal session has in common, and terminals on this computer.
//!
//! A session, local or SSH, reports through a sink: output as it comes, then `Closed` once.
//! Local sessions run the user's shell in a pseudo-terminal (a PTY on Linux, ConPTY on Windows).
//! Session ids start with `l` for local sessions and `s` for SSH sessions (see `ssh.rs`).

use crate::error::{AppError, Result};
use crate::random_hex;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// What a terminal is sent while its session runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TermEvent {
    /// Output of the shell (standard output and standard error alike).
    Data { data: Vec<u8> },
    /// The session ended: the shell exited (with its status), the connection went away, or it
    /// was closed (no status).
    #[serde(rename_all = "camelCase")]
    Closed { exit_status: Option<u32> },
}

pub type TermSink = Box<dyn Fn(TermEvent) + Send + Sync>;

/// Whether a session id names a local session.
pub fn is_local(session_id: &str) -> bool {
    session_id.starts_with('l')
}

fn ended() -> AppError {
    AppError::new("term_closed", "the session has ended")
}

struct LocalSession {
    /// Who opened it (a terminal window's label), so all its sessions end with it.
    owner: String,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

/// Shells running on this computer.
#[derive(Default)]
pub struct LocalTerminals {
    sessions: Arc<Mutex<HashMap<String, LocalSession>>>,
}

/// The user's home folder, where a new shell starts.
fn home() -> Option<std::path::PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(Into::into)
}

impl LocalTerminals {
    /// Start the user's shell in a terminal of `cols` x `rows`. Returns the session id; output
    /// goes to `sink` until it is sent `TermEvent::Closed`.
    pub fn open(&self, owner: &str, cols: u16, rows: u16, sink: TermSink) -> Result<String> {
        let pty_error = |err: anyhow::Error| AppError::new("term_failed", err.to_string());
        let pair = native_pty_system()
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(pty_error)?;
        let mut command = CommandBuilder::new_default_prog();
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        if let Some(home) = home() {
            command.cwd(home);
        }
        let mut child = pair.slave.spawn_command(command).map_err(pty_error)?;
        // The shell holds the other end now; keeping it here would keep the output open forever.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(pty_error)?;
        let writer = pair.master.take_writer().map_err(pty_error)?;
        let killer = child.clone_killer();

        let id = format!("l{}", random_hex(6));
        self.sessions
            .lock()
            .unwrap()
            .insert(id.clone(), LocalSession { owner: owner.to_string(), writer, master: pair.master, killer });

        let sink = Arc::new(sink);
        let (drained, output_done) = mpsc::channel::<()>();
        let output_sink = sink.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => output_sink(TermEvent::Data { data: buffer[..n].to_vec() }),
                }
            }
            let _ = drained.send(());
        });
        let sessions = self.sessions.clone();
        let session_id = id.clone();
        std::thread::spawn(move || {
            let exit_status = child.wait().ok().map(|status| status.exit_code());
            // Let the last output through. A program the shell left running in the background
            // may hold the terminal open, so do not wait for it for long.
            let _ = output_done.recv_timeout(Duration::from_millis(300));
            // Dropping the PTY also ends the output on Windows, where it stays open otherwise.
            sessions.lock().unwrap().remove(&session_id);
            sink(TermEvent::Closed { exit_status });
        });
        Ok(id)
    }

    /// Send keystrokes (or pasted text) to the shell.
    pub fn write(&self, session_id: &str, data: &[u8]) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.get_mut(session_id).ok_or_else(ended)?;
        session.writer.write_all(data).and_then(|()| session.writer.flush()).map_err(|_| ended())
    }

    /// Tell the shell the terminal's new size.
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        let sessions = self.sessions.lock().unwrap();
        let session = sessions.get(session_id).ok_or_else(ended)?;
        session
            .master
            .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|err| AppError::new("term_failed", err.to_string()))
    }

    /// End a session by stopping its shell. Ending one that already ended is not an error.
    pub fn close(&self, session_id: &str) {
        if let Some(session) = self.sessions.lock().unwrap().get_mut(session_id) {
            let _ = session.killer.kill();
        }
    }

    /// End every session opened by `owner` (a terminal window that went away).
    pub fn close_owned_by(&self, owner: &str) {
        for session in self.sessions.lock().unwrap().values_mut().filter(|session| session.owner == owner) {
            let _ = session.killer.kill();
        }
    }

    /// End every session (the app is quitting). They no longer count as open from here on.
    pub fn close_all(&self) {
        for (_, mut session) in self.sessions.lock().unwrap().drain() {
            let _ = session.killer.kill();
        }
    }

    /// Sessions still open.
    pub fn session_count(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[derive(Default)]
    struct Screen {
        text: String,
        exit: Option<Option<u32>>,
    }

    fn wait_for(screen: &Arc<Mutex<Screen>>, done: impl Fn(&Screen) -> bool) {
        let started = Instant::now();
        while !done(&screen.lock().unwrap()) {
            assert!(started.elapsed() < Duration::from_secs(10), "timed out; screen: {}", screen.lock().unwrap().text);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn sink(screen: &Arc<Mutex<Screen>>) -> TermSink {
        let screen = screen.clone();
        Box::new(move |event| {
            let mut screen = screen.lock().unwrap();
            match event {
                TermEvent::Data { data } => screen.text += &String::from_utf8_lossy(&data),
                TermEvent::Closed { exit_status } => screen.exit = Some(exit_status),
            }
        })
    }

    #[test]
    fn a_local_shell_runs_resizes_and_exits() {
        let terminals = LocalTerminals::default();
        let screen = Arc::new(Mutex::new(Screen::default()));
        let id = terminals.open("w1", 80, 24, sink(&screen)).unwrap();
        assert!(is_local(&id));
        terminals.write(&id, b"echo lokal-$((40+2))\n").unwrap();
        wait_for(&screen, |screen| screen.text.contains("lokal-42"));
        terminals.resize(&id, 100, 30).unwrap();
        terminals.write(&id, b"stty size\n").unwrap();
        wait_for(&screen, |screen| screen.text.contains("30 100"));
        terminals.write(&id, b"exit 3\n").unwrap();
        wait_for(&screen, |screen| screen.exit.is_some());
        assert_eq!(screen.lock().unwrap().exit, Some(Some(3)));
        assert_eq!(terminals.session_count(), 0);
        assert_eq!(terminals.write(&id, b"x").unwrap_err().code, "term_closed");
    }

    #[test]
    fn closing_the_owner_stops_its_shells() {
        let terminals = LocalTerminals::default();
        let screen = Arc::new(Mutex::new(Screen::default()));
        terminals.open("w2", 80, 24, sink(&screen)).unwrap();
        terminals.close_owned_by("w2");
        wait_for(&screen, |screen| screen.exit.is_some());
        assert_eq!(terminals.session_count(), 0);
    }
}

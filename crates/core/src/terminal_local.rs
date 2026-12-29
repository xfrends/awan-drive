//! Shells on this computer, in a pseudo-terminal (see `terminal.rs`).

use super::{TermEvent, TermSink};
use crate::error::{AppError, Result};
use crate::random_hex;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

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

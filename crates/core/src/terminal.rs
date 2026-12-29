//! What every terminal session has in common, and terminals on this computer.
//!
//! A session, local or SSH, reports through a sink: output as it comes, then `Closed` once.
//! Local sessions run the user's shell in a pseudo-terminal (a PTY on Linux, ConPTY on Windows).
//! Session ids start with `l` for local sessions and `s` for SSH sessions (see `ssh.rs`).

use serde::Serialize;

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

/// Shells on this computer. Android has none to offer.
#[cfg(not(target_os = "android"))]
pub use local::LocalTerminals;

#[cfg(not(target_os = "android"))]
#[path = "terminal_local.rs"]
mod local;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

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

//! Awan Drive: the pages and the commands they call. All real work is in the `awan-core` crate.

mod commands;
#[cfg(desktop)]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;

use awan_core::db::{DbConnections, DbQueries, DbSessions};
use awan_core::files::FileSessions;
use awan_core::net::remote::Remote;
use awan_core::ssh::SshManager;
#[cfg(desktop)]
use awan_core::terminal::LocalTerminals;
#[cfg(desktop)]
pub use desktop::run;
#[cfg(target_os = "android")]
pub use mobile::run;
use std::sync::Arc;

/// Saved hosts, every terminal session (SSH or local), and the file browsers with their
/// transfers. Independent of the core, so they work even when rclone is missing.
pub struct TerminalState {
    pub ssh: Arc<SshManager>,
    /// Paired computers, and this one for its paired devices.
    pub remote: Arc<Remote>,
    #[cfg(desktop)]
    pub local: Arc<LocalTerminals>,
    pub files: Arc<FileSessions>,
    pub db: Arc<DbConnections>,
    pub dbs: Arc<DbSessions>,
    pub queries: Arc<DbQueries>,
}

impl TerminalState {
    #[cfg(desktop)]
    pub fn session_count(&self) -> usize {
        self.ssh.session_count() + self.local.session_count()
    }

    #[cfg(desktop)]
    pub fn close_owned_by(&self, owner: &str) {
        self.ssh.close_owned_by(owner);
        self.local.close_owned_by(owner);
        self.files.close_owned_by(owner);
        self.dbs.close_owned_by(owner);
    }

    pub fn close_all(&self) {
        self.ssh.close_all();
        #[cfg(desktop)]
        self.local.close_all();
        self.files.close_all();
        self.dbs.close_all();
    }
}

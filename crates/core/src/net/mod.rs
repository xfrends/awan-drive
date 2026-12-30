//! Reaching the user's other computers from anywhere, over WireGuard.
//!
//! A computer that lets others in is a *host*: it has a room on public Nostr relays, or on the
//! user's own server (`server/` in the repository, on Cloudflare), where the devices paired with it find it. Everything said in
//! the room is encrypted, and it is only used to exchange addresses (`room.rs`); after that the
//! devices are connected directly (`tunnel.rs`). `link.rs` puts the two together, `serve.rs` is what a
//! host offers, and `remote.rs` is what the app sees of it all.

/// Where a host's own SSH server is in its tunnel.
pub const SSH_PORT: u16 = 22;
/// Where a host tells which web ports it shares.
pub const INFO_PORT: u16 = 1;
/// Where a device takes the connections its owner shares with it (`share.rs`).
pub const SHARE_PORT: u16 = 2;

pub mod link;
pub mod pairing;
pub mod remote;
pub mod room;
#[cfg(not(target_os = "android"))]
pub mod serve;
#[cfg(not(target_os = "android"))]
pub mod sftp_server;
pub mod share;
pub mod stun;
pub mod tunnel;

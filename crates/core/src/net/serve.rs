//! What a host offers its paired devices, inside the tunnel only: an SSH server for terminals and
//! files, and the web servers of this computer that its owner chose to share.
//!
//! The tunnel already knows which device is calling, so the SSH server asks for no password. Its
//! key is made anew each time: the device knows the host by its WireGuard key.

use super::link::Host;
use super::sftp_server::Files;
use super::tunnel::TunnelStream;
use super::share::{Offers, QUESTION};
use super::{INFO_PORT, SHARE_PORT, SSH_PORT};
use crate::terminal::{LocalTerminals, TermEvent};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelMsg};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

/// The services of a host; they end when this is dropped.
pub struct Services {
    _ssh: JoinSet<()>,
    _web: JoinSet<()>,
    _share: JoinSet<()>,
}

impl Services {
    pub fn start(host: &Host, web_ports: &[u16], offers: Arc<Offers>) -> Self {
        Self { _ssh: serve_ssh(host), _web: serve_web(host, web_ports), _share: serve_offers(host, offers) }
    }
}

fn serve_ssh(host: &Host) -> JoinSet<()> {
    let key = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&super::tunnel::random()));
    let config = Arc::new(russh::server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::ZERO,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..Default::default()
    });
    let mut listener = host.tunnel.listen(SSH_PORT);
    let mut tasks = JoinSet::new();
    tasks.spawn(async move {
        let mut connections = JoinSet::new();
        while let Some((stream, _)) = listener.accept().await {
            while connections.try_join_next().is_some() {}
            let config = config.clone();
            connections.spawn(async move {
                if let Ok(session) = russh::server::run_stream(config, stream, Connection).await {
                    let _ = session.await;
                }
            });
        }
    });
    tasks
}

/// The tunnel says which device asks, and it only hears of what is meant for it.
fn serve_offers(host: &Host, offers: Arc<Offers>) -> JoinSet<()> {
    let mut listener = host.tunnel.listen(SHARE_PORT);
    let mut tasks = JoinSet::new();
    tasks.spawn(async move {
        let mut connections = JoinSet::new();
        while let Some((mut stream, device)) = listener.accept().await {
            while connections.try_join_next().is_some() {}
            let offers = offers.clone();
            connections.spawn(async move {
                let mut question = [0; QUESTION];
                if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(15), stream.read_exact(&mut question)).await {
                    let _ = stream.write_all(&offers.answer(device, &question)).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });
    tasks
}

fn serve_web(host: &Host, ports: &[u16]) -> JoinSet<()> {
    let mut tasks = JoinSet::new();
    let mut info = host.tunnel.listen(INFO_PORT);
    let list = serde_json::to_vec(ports).expect("a list of numbers");
    tasks.spawn(async move {
        while let Some((mut stream, _)) = info.accept().await {
            let _ = stream.write_all(&list).await;
        }
    });
    for port in ports.iter().copied().filter(|port| ![SSH_PORT, INFO_PORT, SHARE_PORT].contains(port)) {
        let mut listener = host.tunnel.listen(port);
        tasks.spawn(async move {
            let mut connections = JoinSet::new();
            while let Some((stream, _)) = listener.accept().await {
                while connections.try_join_next().is_some() {}
                connections.spawn(forward(stream, port));
            }
        });
    }
    tasks
}

/// Join a connection from a device with one to a port of this computer.
async fn forward(mut stream: TunnelStream, port: u16) {
    if let Ok(mut local) = local_port(port).await {
        let _ = tokio::io::copy_bidirectional(&mut stream, &mut local).await;
    }
}

/// Development servers often listen on only one of the two.
async fn local_port(port: u16) -> std::io::Result<TcpStream> {
    match TcpStream::connect(("127.0.0.1", port)).await {
        Ok(stream) => Ok(stream),
        Err(_) => TcpStream::connect(("::1", port)).await,
    }
}

struct Connection;

impl russh::server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, session: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        tokio::spawn(serve_channel(channel, session.handle()));
        Ok(())
    }

    /// A tunnel to a database, say. The device has a shell here anyway.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let (host, port) = (host.to_string(), port as u16);
        // Connecting may take long; the other channels go on meanwhile.
        tokio::spawn(async move {
            if let Ok(Ok(mut target)) = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect((host, port))).await {
                reply.accept().await;
                let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut target).await;
            }
        });
        Ok(())
    }
}

/// One session channel: it becomes a terminal or a file browser with its first request for one.
async fn serve_channel(mut channel: Channel<Msg>, session: russh::server::Handle) {
    let id = channel.id();
    let mut size = (80, 24);
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::RequestPty { want_reply, col_width, row_height, .. } => {
                size = (col_width, row_height);
                if want_reply {
                    let _ = session.channel_success(id).await;
                }
            }
            ChannelMsg::RequestShell { want_reply } => {
                if want_reply {
                    let _ = session.channel_success(id).await;
                }
                return serve_shell(channel, session, size).await;
            }
            ChannelMsg::RequestSubsystem { want_reply, name } if name == "sftp" => {
                if want_reply {
                    let _ = session.channel_success(id).await;
                }
                return russh_sftp::server::run(channel.into_stream(), Files::everything()).await;
            }
            ChannelMsg::RequestSubsystem { want_reply: true, .. } | ChannelMsg::Exec { want_reply: true, .. } => {
                let _ = session.channel_failure(id).await;
            }
            ChannelMsg::Close => return,
            _ => {}
        }
    }
}

fn cells(size: u32) -> u16 {
    size.clamp(1, 1000) as u16
}

async fn serve_shell(mut channel: Channel<Msg>, session: russh::server::Handle, (cols, rows): (u32, u32)) {
    let id = channel.id();
    let terminals = Arc::new(LocalTerminals::default());
    // Bounded, so a program that prints without end waits for the network.
    let (output, mut printed) = tokio::sync::mpsc::channel(32);
    let sink = Box::new(move |event| {
        let _ = output.blocking_send(event);
    });
    let Ok(shell) = terminals.open("", cells(cols), cells(rows), sink) else {
        let _ = session.data(id, &b"The shell could not be started.\r\n"[..]).await;
        let _ = session.close(id).await;
        return;
    };
    // A program that does not read holds up what is typed; that must not hold up the output.
    let (input, typed) = std::sync::mpsc::channel::<Vec<u8>>();
    let (writer, target) = (terminals.clone(), shell.clone());
    std::thread::spawn(move || while typed.recv().is_ok_and(|data| writer.write(&target, &data).is_ok()) {});

    loop {
        tokio::select! {
            event = printed.recv() => match event {
                Some(TermEvent::Data { data }) => if session.data(id, data).await.is_err() {
                    break;
                },
                Some(TermEvent::Closed { exit_status }) => {
                    let _ = session.exit_status_request(id, exit_status.unwrap_or(0)).await;
                    break;
                }
                None => break,
            },
            message = channel.wait() => match message {
                Some(ChannelMsg::Data { data }) => {
                    let _ = input.send(data.to_vec());
                }
                Some(ChannelMsg::WindowChange { col_width, row_height, .. }) => {
                    let _ = terminals.resize(&shell, cells(col_width), cells(row_height));
                }
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
        }
    }
    terminals.close(&shell);
    let _ = session.eof(id).await;
    let _ = session.close(id).await;
}

//! Local ends of core port proxies (ADR 0042). After the UI kernel has called
//! `proxy.open` on a connection, it asks the shell for a URL the app's webviews and the
//! system browser can load:
//!
//! - the local core: the port is on this machine, so the URL is `http://localhost:<port>/`;
//! - a core over TLS: the shell listens on a free loopback port and tunnels each TCP
//!   connection through its own `/proxy` WebSocket, attached with the device token (which
//!   never leaves the shell) and the proxy's ticket;
//! - a core over SSH: the same listener, with each TCP connection forwarded by `ssh -W`.
//!
//! The shell does not read the bytes; HTTP and WebSocket traffic pass alike.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::remote;
use crate::ssh;

/// Most bytes read from a local connection before they are sent as one frame.
const CHUNK: usize = 64 * 1024;

/// Where a proxied port is reached from this machine.
#[derive(Clone)]
pub enum Target {
    /// The local core: the port is on this machine.
    Direct,
    /// A core over TLS: one attached `/proxy` WebSocket per TCP connection.
    Tls {
        /// `host:port` of the core.
        address: String,
        /// The pinned certificate fingerprint.
        fingerprint: String,
        /// The device token; never leaves the shell.
        token: String,
        /// Proxy id from `proxy.open`.
        id: String,
        /// The proxy's ticket from `proxy.open`.
        ticket: String,
    },
    /// A core over SSH: `ssh -W` per TCP connection.
    Ssh {
        /// The `ssh` program.
        program: PathBuf,
        /// The SSH destination.
        destination: String,
    },
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Target::Direct => f.write_str("Direct"),
            Target::Tls { address, id, .. } => f
                .debug_struct("Tls")
                .field("address", address)
                .field("id", id)
                .finish_non_exhaustive(),
            Target::Ssh { destination, .. } => f
                .debug_struct("Ssh")
                .field("destination", destination)
                .finish_non_exhaustive(),
        }
    }
}

/// Listening proxies, by key (the connection and proxy id). Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct LocalProxies {
    inner: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
}

impl LocalProxies {
    fn map(&self) -> MutexGuard<'_, HashMap<String, JoinHandle<()>>> {
        // The map stays consistent even if a holder panicked.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Starts serving `port` through `target` under `key`; returns the URL to load.
    /// A key already listening is replaced.
    pub async fn listen(&self, key: String, port: u16, target: Target) -> std::io::Result<String> {
        if let Target::Direct = target {
            return Ok(format!("http://localhost:{port}/"));
        }
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let local = listener.local_addr()?.port();
        let task = tokio::spawn(serve(listener, port, target));
        if let Some(old) = self.map().insert(key, task) {
            old.abort();
        }
        Ok(format!("http://127.0.0.1:{local}/"))
    }

    /// Stops serving `key` and ends its connections. False if it was not listening.
    pub fn close(&self, key: &str) -> bool {
        match self.map().remove(key) {
            Some(task) => {
                task.abort();
                true
            }
            None => false,
        }
    }

    /// Stops every proxy whose key starts with `prefix` (a closed connection's).
    pub fn close_prefix(&self, prefix: &str) {
        self.map().retain(|k, task| {
            let keep = !k.starts_with(prefix);
            if !keep {
                task.abort();
            }
            keep
        });
    }

    /// The number of listening proxies.
    pub fn len(&self) -> usize {
        self.map().len()
    }

    /// True when none is listening.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Accepts local connections until aborted; dropping the set ends their tunnels too.
async fn serve(listener: TcpListener, port: u16, target: Target) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((tcp, _)) = accepted else { continue };
                conns.spawn(tunnel(tcp, port, target.clone()));
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
}

async fn tunnel(tcp: TcpStream, port: u16, target: Target) {
    match target {
        Target::Direct => {}
        Target::Tls {
            address,
            fingerprint,
            token,
            id,
            ticket,
        } => {
            // On failure the browser sees the connection close; the shell keeps no log.
            if let Ok(ws) = remote::attach_proxy(&address, &fingerprint, &token, &id, &ticket).await
            {
                pipe_ws(ws, tcp).await;
            }
        }
        Target::Ssh {
            program,
            destination,
        } => {
            if let Ok(s) = ssh::spawn_forward(&program, &destination, port) {
                let (mut read, mut write) = tcp.into_split();
                let (mut out, mut inp) = (s.stdout, s.stdin);
                tokio::select! {
                    _ = tokio::io::copy(&mut read, &mut inp) => {}
                    _ = tokio::io::copy(&mut out, &mut write) => {}
                }
            }
        }
    }
}

/// Copies bytes between a local TCP connection and an attached `/proxy` WebSocket until
/// either side closes.
pub async fn pipe_ws<S, T>(ws: WebSocketStream<S>, tcp: T)
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    let (mut read, mut write) = tokio::io::split(tcp);
    let down = async {
        while let Some(msg) = stream.next().await {
            match msg {
                Ok(Message::Binary(b)) => {
                    if write.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = write.shutdown().await;
    };
    let up = async {
        let mut buf = vec![0u8; CHUNK];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let frame = Message::Binary(Bytes::copy_from_slice(&buf[..n]));
                    if sink.send(frame).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    tokio::select! {
        () = down => {}
        () = up => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_local_core_is_reached_directly() {
        let p = LocalProxies::default();
        let url = p
            .listen("c1/px-1".into(), 5173, Target::Direct)
            .await
            .unwrap();
        assert_eq!(url, "http://localhost:5173/");
        assert!(p.is_empty(), "nothing listens for the local core");
    }

    #[tokio::test]
    async fn closing_stops_the_listener() {
        let p = LocalProxies::default();
        let target = Target::Ssh {
            program: PathBuf::from("/nonexistent/ssh"),
            destination: "host".into(),
        };
        let url = p
            .listen("c1/px-1".into(), 80, target.clone())
            .await
            .unwrap();
        let port: u16 = url
            .trim_start_matches("http://127.0.0.1:")
            .trim_end_matches('/')
            .parse()
            .unwrap();
        p.listen("c2/px-2".into(), 80, target).await.unwrap();
        assert_eq!(p.len(), 2);
        p.close_prefix("c1/");
        assert_eq!(p.len(), 1);
        assert!(!p.close("c1/px-1"));
        assert!(p.close("c2/px-2"));
        // The aborted listener lets go of its port: binding it again succeeds.
        let mut rebound = None;
        for _ in 0..100 {
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(l) => {
                    rebound = Some(l);
                    break;
                }
                Err(_) => tokio::task::yield_now().await,
            }
        }
        assert!(rebound.is_some(), "port {port} is still taken");
    }

    #[test]
    fn debug_output_hides_the_token_and_ticket() {
        let t = Target::Tls {
            address: "core:7463".into(),
            fingerprint: "fp".into(),
            token: "tok-secret".into(),
            id: "px-1".into(),
            ticket: "tick-secret".into(),
        };
        let s = format!("{t:?}");
        assert!(
            !s.contains("tok-secret") && !s.contains("tick-secret"),
            "{s}"
        );
    }
}

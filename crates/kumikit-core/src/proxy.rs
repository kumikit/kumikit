//! Port proxies (`proxy.open`, `proxy.close`, `proxy.attach`; ADR 0042): a client reaches a
//! loopback port on the core's machine. A local connection is told the port and connects
//! to it itself. A paired remote connection also gets a ticket: the client then opens one
//! `/proxy` WebSocket per TCP connection, presents the device token and the ticket in
//! `proxy.attach`, and from then on the socket's binary frames are the TCP bytes.
//!
//! A proxy lives as long as the connection that opened it, or until `proxy.close`; its
//! tunnels end with it. Only `127.0.0.1` and `::1` are ever dialled.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Bytes, Message};

/// Most bytes read from the port before they are sent as one frame.
const CHUNK: usize = 64 * 1024;

/// Open proxies, shared by every connection of a core. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Proxies {
    inner: Arc<Mutex<HashMap<String, Entry>>>,
}

#[derive(Debug)]
struct Entry {
    port: u16,
    /// The paired device that opened it; `None` for a local connection.
    device: Option<String>,
    /// Present on proxies opened by a paired device.
    ticket: Option<String>,
    /// Dropped when the proxy closes, which ends its tunnels.
    _alive: watch::Sender<()>,
    alive: watch::Receiver<()>,
}

/// What `proxy.open` hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// Proxy id.
    pub id: String,
    /// The ticket a `/proxy` WebSocket presents; only for paired devices.
    pub ticket: Option<String>,
}

/// Why `proxy.attach` was refused. Deliberately vague to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachRefused;

impl std::fmt::Display for AttachRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no such proxy, or the ticket does not match")
    }
}

impl std::error::Error for AttachRefused {}

impl Proxies {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        // The map stays consistent even if a holder panicked.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Opens a proxy to `port` for `device` (`None`: a local connection).
    pub fn open(&self, port: u16, device: Option<String>) -> std::io::Result<Opened> {
        let id = format!("px-{}", random_hex(12)?);
        let ticket = match device {
            Some(_) => Some(random_hex(32)?),
            None => None,
        };
        let (tx, rx) = watch::channel(());
        self.map().insert(
            id.clone(),
            Entry {
                port,
                device,
                ticket: ticket.clone(),
                _alive: tx,
                alive: rx,
            },
        );
        Ok(Opened { id, ticket })
    }

    /// Closes a proxy and ends its tunnels. False if it was not open.
    pub fn close(&self, id: &str) -> bool {
        self.map().remove(id).is_some()
    }

    /// The number of open proxies.
    pub fn len(&self) -> usize {
        self.map().len()
    }

    /// True when no proxy is open.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Checks a `proxy.attach`: the proxy is open, was opened by `device`, and `ticket`
    /// matches. Returns the port and a receiver that fails once the proxy closes.
    pub fn attach(
        &self,
        id: &str,
        device: &str,
        ticket: &str,
    ) -> Result<(u16, watch::Receiver<()>), AttachRefused> {
        let map = self.map();
        let entry = map.get(id).ok_or(AttachRefused)?;
        let same_device = entry.device.as_deref() == Some(device);
        let same_ticket = entry
            .ticket
            .as_deref()
            .is_some_and(|t| constant_time_eq(t.as_bytes(), ticket.as_bytes()));
        if same_device && same_ticket {
            Ok((entry.port, entry.alive.clone()))
        } else {
            Err(AttachRefused)
        }
    }
}

fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Connects to `port` on the loopback interface, IPv4 first, then IPv6.
pub async fn dial(port: u16) -> std::io::Result<TcpStream> {
    match TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
        Ok(s) => Ok(s),
        Err(_) => TcpStream::connect(SocketAddr::from((Ipv6Addr::LOCALHOST, port))).await,
    }
}

/// Copies bytes between an attached `/proxy` WebSocket and a TCP stream until either side
/// closes or `alive` reports the proxy closed.
pub async fn pipe<S, T>(ws: WebSocketStream<S>, tcp: T, mut alive: watch::Receiver<()>)
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    let (mut read, mut write) = tokio::io::split(tcp);
    let up = async {
        // WebSocket → TCP.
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
    let down = async {
        // TCP → WebSocket.
        let mut buf = vec![0u8; CHUNK];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sink
                        .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    tokio::select! {
        // Either direction ending ends the tunnel: a half-closed HTTP/1.1 connection
        // is not worth keeping for a dev server.
        () = up => {}
        () = down => {}
        _ = alive.changed() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_opening_device_with_the_ticket_attaches() {
        let p = Proxies::default();
        let o = p.open(5173, Some("dev-a".into())).unwrap();
        let ticket = o.ticket.clone().unwrap();
        assert_eq!(ticket.len(), 64);
        assert!(p.attach(&o.id, "dev-a", &ticket).is_ok());
        assert_eq!(
            p.attach(&o.id, "dev-b", &ticket).unwrap_err(),
            AttachRefused
        );
        assert_eq!(p.attach(&o.id, "dev-a", "nope").unwrap_err(), AttachRefused);
        assert_eq!(
            p.attach("px-other", "dev-a", &ticket).unwrap_err(),
            AttachRefused
        );
    }

    #[test]
    fn local_proxies_have_no_ticket_and_cannot_be_attached() {
        let p = Proxies::default();
        let o = p.open(8080, None).unwrap();
        assert_eq!(o.ticket, None);
        assert_eq!(p.attach(&o.id, "", "").unwrap_err(), AttachRefused);
    }

    #[tokio::test]
    async fn closing_a_proxy_ends_its_tunnels() {
        let p = Proxies::default();
        let o = p.open(1, Some("d".into())).unwrap();
        let (_, mut alive) = p.attach(&o.id, "d", o.ticket.as_deref().unwrap()).unwrap();
        assert!(p.close(&o.id));
        assert!(alive.changed().await.is_err());
        assert!(!p.close(&o.id));
        assert!(p.is_empty());
    }
}

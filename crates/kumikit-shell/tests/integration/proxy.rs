//! The shell's local end of a port proxy, through a real core with remote access on
//! loopback (ADR 0042): `proxy.open` on a paired TLS connection, then plain TCP to the
//! shell's listener reaches a loopback port on the core's machine.

use std::process::Stdio;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use kumikit_protocol::PROTOCOL_VERSION;
use kumikit_shell::proxy::{LocalProxies, Target};
use kumikit_shell::remote;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

use crate::local_core::{core_bin, short_tmp};

const DEADLINE: Duration = Duration::from_secs(60);

async fn local_call(address: &str, calls: &[(&str, Value)]) -> Vec<Value> {
    let stream = kumikit_shell::transport::connect(address).await.unwrap();
    let mut s = BufReader::new(stream);
    let mut out = Vec::new();
    let hello = json!({"protocol": PROTOCOL_VERSION.to_string(), "client": {"name": "shell-test", "version": "0"}});
    for (i, (method, params)) in std::iter::once(&("core.hello", hello))
        .chain(calls.iter())
        .enumerate()
    {
        let msg = json!({"jsonrpc": "2.0", "id": i, "method": method, "params": params});
        s.get_mut()
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        s.read_line(&mut line).await.unwrap();
        out.push(serde_json::from_str::<Value>(&line).unwrap()["result"].clone());
    }
    out.remove(0);
    out
}

async fn ws_call(ws: &mut remote::Ws, id: i64, method: &str, params: Value) -> Value {
    let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    ws.send(Message::text(msg.to_string())).await.unwrap();
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["id"] == id {
                    return v;
                }
            }
            Some(Ok(_)) => {}
            other => panic!("remote closed: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tls_core_s_loopback_port_is_served_on_a_local_port() {
    tokio::time::timeout(DEADLINE, async {
        let root = tempfile::Builder::new()
            .prefix("kkp")
            .tempdir_in(short_tmp())
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(unix)]
        let address = root.path().join("s.sock").to_str().unwrap().to_owned();
        #[cfg(windows)]
        let address = format!(
            r"\\.\pipe\kumikit-proxy-{}",
            root.path().file_name().unwrap().to_str().unwrap()
        );
        let mut child = tokio::process::Command::new(core_bin())
            .args(["serve", "--socket", &address, "--data-dir"])
            .arg(root.path().join("data"))
            .args(["--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let remote_line = lines.next_line().await.unwrap().unwrap();
        let _ready = lines.next_line().await.unwrap().unwrap();
        let (url, fingerprint) = remote_line
            .strip_prefix("remote ")
            .unwrap()
            .split_once(' ')
            .unwrap();
        let core_addr = url
            .strip_prefix("wss://")
            .and_then(|u| u.strip_suffix("/rpc"))
            .unwrap()
            .to_owned();

        // An echo server on the core's loopback.
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = echo.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 256];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let r = local_call(
            &address,
            &[
                ("auth.pairing.create", json!({})),
                ("core.config.set", json!({"allowRemotePorts": true})),
            ],
        )
        .await;
        let code = r[0]["code"].as_str().unwrap().to_owned();
        let paired = remote::pair(&core_addr, fingerprint, &code, "shell-test")
            .await
            .unwrap();
        let mut ws = remote::connect(&core_addr, fingerprint, &paired.token)
            .await
            .unwrap();
        let hello = json!({"protocol": PROTOCOL_VERSION.to_string(), "client": {"name": "shell-test", "version": "0"}});
        ws_call(&mut ws, 1, "core.hello", hello).await;
        let opened = ws_call(&mut ws, 2, "proxy.open", json!({"port": port})).await;
        let id = opened["result"]["id"].as_str().unwrap().to_owned();
        let ticket = opened["result"]["ticket"].as_str().unwrap().to_owned();

        let proxies = LocalProxies::default();
        let served = proxies
            .listen(
                format!("c1/{id}"),
                port,
                Target::Tls {
                    address: core_addr.clone(),
                    fingerprint: fingerprint.to_owned(),
                    token: paired.token.clone(),
                    id: id.clone(),
                    ticket,
                },
            )
            .await
            .unwrap();
        let local = served
            .strip_prefix("http://")
            .and_then(|u| u.strip_suffix('/'))
            .unwrap()
            .to_owned();
        // Two connections at once, each with its own tunnel.
        let mut a = TcpStream::connect(&local).await.unwrap();
        let mut b = TcpStream::connect(&local).await.unwrap();
        a.write_all(b"first").await.unwrap();
        b.write_all(b"second").await.unwrap();
        let mut got = [0u8; 6];
        b.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"second");
        let mut got = [0u8; 5];
        a.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"first");

        // Closing the proxy on the core ends the tunnels: the local side reads EOF.
        let closed = ws_call(&mut ws, 3, "proxy.close", json!({"id": id})).await;
        assert_eq!(closed["result"], json!({}));
        let mut rest = Vec::new();
        assert_eq!(a.read_to_end(&mut rest).await.unwrap_or(0), 0);
        assert!(proxies.close(&format!("c1/{id}")));
        let _ = child.kill().await;
    })
    .await
    .expect("timed out");
}

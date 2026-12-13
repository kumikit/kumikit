//! Port proxies (ADR 0042): `proxy.open` and `proxy.close` on local and remote
//! connections, and `/proxy` tunnels through a remote test core.

use crate::support;

use futures_util::{SinkExt, StreamExt};
use kumikit_protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use support::{Client, Core, DEADLINE, Dirs, RemoteInfo, Ws};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

fn err_code(r: &Value) -> &str {
    r["error"]["data"]["code"].as_str().unwrap_or("")
}

async fn within<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(DEADLINE, f).await.expect("timed out")
}

/// A loopback server answering every connection with what it read, prefixed.
async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut out = b"echo:".to_vec();
                    out.extend_from_slice(&buf[..n]);
                    if s.write_all(&out).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// Sends a request on a remote WebSocket and reads frames until its response.
async fn request(ws: &mut Ws, id: i64, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["id"] == id {
                    return v;
                }
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            other => panic!("remote closed unexpectedly: {other:?}"),
        }
    }
}

/// A `/proxy` WebSocket to the remote core, not yet attached.
async fn tunnel(info: &RemoteInfo) -> Ws {
    let url = info.url.replace("/rpc", "/proxy");
    tokio_tungstenite::client_async(url.as_str(), support::tls(info).await)
        .await
        .unwrap()
        .0
}

/// Reads binary frames until `want` bytes arrived.
async fn read_bytes(ws: &mut Ws, want: usize) -> Vec<u8> {
    let mut got = Vec::new();
    while got.len() < want {
        match ws.next().await {
            Some(Ok(Message::Binary(b))) => got.extend_from_slice(&b),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            other => panic!("tunnel ended early: {other:?}"),
        }
    }
    got
}

/// True once the WebSocket is closed (a close frame, an error or the end).
async fn closes(ws: &mut Ws) -> bool {
    loop {
        match ws.next().await {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return true,
            Some(Ok(Message::Binary(_) | Message::Text(_))) => return false,
            Some(Ok(_)) => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_connection_opens_and_closes_proxies_without_a_ticket() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;

        let zero = c.request("proxy.open", json!({ "port": 0 })).await;
        assert_eq!(err_code(&zero), "invalid_params", "{zero}");

        let opened = c.call("proxy.open", json!({ "port": 5173 })).await;
        assert_eq!(opened["port"], 5173);
        assert!(opened["id"].as_str().unwrap().starts_with("px-"));
        assert!(opened.get("ticket").is_none(), "{opened}");

        let closed = c.call("proxy.close", json!({ "id": opened["id"] })).await;
        assert_eq!(closed, json!({}));
        let again = c
            .request("proxy.close", json!({ "id": opened["id"] }))
            .await;
        assert_eq!(err_code(&again), "not_found", "{again}");

        // proxy.attach belongs to /proxy sockets only.
        let attach = c
            .request(
                "proxy.attach",
                json!({ "token": "t", "id": "px-1", "ticket": "x" }),
            )
            .await;
        assert_eq!(err_code(&attach), "invalid_request", "{attach}");
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_device_tunnels_a_loopback_port_once_the_user_allows_it() {
    within(async {
        let dirs = Dirs::new();
        let (core, info) = Core::start_remote(&dirs, &[], false).await;
        let mut local = Client::hello(&dirs.address).await;
        let port = echo_server().await;

        let code = local.call("auth.pairing.create", json!({})).await["code"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut rws = support::ws(&info).await;
        let paired = request(
            &mut rws,
            1,
            "auth.pair",
            json!({ "code": code, "deviceName": "Laptop" }),
        )
        .await;
        let token = paired["result"]["token"].as_str().unwrap().to_owned();
        let hello = request(
            &mut rws,
            2,
            "core.hello",
            json!({ "protocol": PROTOCOL_VERSION.to_string(), "client": { "name": "remote-test", "version": "0" } }),
        )
        .await;
        assert!(hello.get("result").is_some(), "{hello}");

        // Off by default for paired devices.
        let refused = request(&mut rws, 3, "proxy.open", json!({ "port": port })).await;
        assert_eq!(err_code(&refused), "permission_denied", "{refused}");

        let home = local.call("core.config.get", json!({})).await["homeDir"].clone();
        let updated = local
            .call("core.config.set", json!({ "allowRemotePorts": true }))
            .await;
        assert_eq!(updated["allowRemotePorts"], json!(true));
        assert_eq!(updated["homeDir"], home, "homeDir is left alone");

        let opened = request(&mut rws, 4, "proxy.open", json!({ "port": port })).await;
        let id = opened["result"]["id"].as_str().unwrap().to_owned();
        let ticket = opened["result"]["ticket"].as_str().unwrap().to_owned();

        // A wrong ticket, or the token of nobody, is refused.
        let mut bad = tunnel(&info).await;
        let r = request(
            &mut bad,
            1,
            "proxy.attach",
            json!({ "token": token, "id": id, "ticket": "0".repeat(64) }),
        )
        .await;
        assert_eq!(err_code(&r), "unauthenticated", "{r}");
        let mut bad = tunnel(&info).await;
        let r = request(
            &mut bad,
            1,
            "proxy.attach",
            json!({ "token": "not-a-token", "id": id, "ticket": ticket }),
        )
        .await;
        assert_eq!(err_code(&r), "unauthenticated", "{r}");

        // The right ones carry bytes both ways.
        let mut t = tunnel(&info).await;
        let r = request(
            &mut t,
            1,
            "proxy.attach",
            json!({ "token": token, "id": id, "ticket": ticket }),
        )
        .await;
        assert_eq!(r["result"], json!({}), "{r}");
        t.send(Message::binary(b"GET / HTTP/1.1\r\n\r\n".to_vec()))
            .await
            .unwrap();
        let got = read_bytes(&mut t, 23).await;
        assert_eq!(got, b"echo:GET / HTTP/1.1\r\n\r\n");

        // Closing the proxy ends its tunnel, and the ticket stops working.
        let closed = request(&mut rws, 5, "proxy.close", json!({ "id": id })).await;
        assert_eq!(closed["result"], json!({}), "{closed}");
        assert!(closes(&mut t).await);
        let mut late = tunnel(&info).await;
        let r = request(
            &mut late,
            1,
            "proxy.attach",
            json!({ "token": token, "id": id, "ticket": ticket }),
        )
        .await;
        assert_eq!(err_code(&r), "unauthenticated", "{r}");

        // A proxy also ends with the connection that opened it.
        let opened = request(&mut rws, 6, "proxy.open", json!({ "port": port })).await;
        let id = opened["result"]["id"].as_str().unwrap().to_owned();
        let ticket = opened["result"]["ticket"].as_str().unwrap().to_owned();
        let mut t = tunnel(&info).await;
        let r = request(
            &mut t,
            1,
            "proxy.attach",
            json!({ "token": token, "id": id, "ticket": ticket }),
        )
        .await;
        assert_eq!(r["result"], json!({}), "{r}");
        let _ = rws.close(None).await;
        assert!(closes(&mut t).await);
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn proxy_listeners_lists_a_port_the_test_opens_behind_the_same_gate() {
    within(async {
        let dirs = Dirs::new();
        let (_core, info) = Core::start_remote(&dirs, &[], false).await;
        let mut local = Client::hello(&dirs.address).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // A local connection may list ports. On Linux the test's own process owns it.
        let listed = local.call("proxy.listeners", json!({})).await;
        let mine = listed["listeners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["port"] == port)
            .cloned()
            .unwrap_or_else(|| panic!("port {port} not in {listed}"));
        assert_eq!(mine["address"], "127.0.0.1");
        if cfg!(target_os = "linux") {
            assert_eq!(mine["pid"], std::process::id());
        }

        // A paired device needs "Allow port forwarding over remote access", as for
        // `proxy.open`.
        let code = local.call("auth.pairing.create", json!({})).await["code"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut rws = support::ws(&info).await;
        request(
            &mut rws,
            1,
            "auth.pair",
            json!({ "code": code, "deviceName": "Laptop" }),
        )
        .await;
        request(
            &mut rws,
            2,
            "core.hello",
            json!({ "protocol": PROTOCOL_VERSION.to_string(), "client": { "name": "remote-test", "version": "0" } }),
        )
        .await;
        let refused = request(&mut rws, 3, "proxy.listeners", json!({})).await;
        assert_eq!(err_code(&refused), "permission_denied", "{refused}");
        local
            .call("core.config.set", json!({ "allowRemotePorts": true }))
            .await;
        let listed = request(&mut rws, 4, "proxy.listeners", json!({})).await;
        assert!(
            listed["result"]["listeners"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["port"] == port),
            "{listed}"
        );
        drop(listener);
    })
    .await;
}

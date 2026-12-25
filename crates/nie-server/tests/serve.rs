//! The real listener: port fallback, moving to a new port when the user changes it, shutdown.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nie_app::{AppConfig, Workspace};
use nie_server::{bind_with_fallback, start, ServerOptions};
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

/// A blocking HTTP/1.1 request with an explicit Host, returning (status, parsed JSON body).
fn http(port: u16, host: &str, method: &str, path: &str, body: Option<&Value>) -> std::io::Result<(u16, Value)> {
    let mut stream = TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().unwrap(), Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let payload = body.map(Value::to_string).unwrap_or_default();
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if body.is_some() {
        request.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", payload.len()));
    }
    request.push_str("\r\n");
    request.push_str(&payload);
    stream.write_all(request.as_bytes())?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let status = response
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| std::io::Error::other("no status line"))?;
    let body = response.split("\r\n\r\n").nth(1).unwrap_or("");
    Ok((status, serde_json::from_str(body).unwrap_or(Value::Null)))
}

fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn workspace() -> (TempDir, Arc<Workspace>) {
    let dir = tempdir().unwrap();
    let ws = Workspace::open(AppConfig::new(dir.path().join("data"))).unwrap();
    (dir, Arc::new(ws))
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn wait_for(mut condition: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_answers_real_http_on_loopback_and_refuses_other_host_names() {
    let (_dir, ws) = workspace();
    let server = start(ws, ServerOptions::default()).await.unwrap();
    let port = server.port();
    assert!(server.url().starts_with(&format!("http://127.0.0.1:{port}")));

    let (status, body) = http(port, &local(port), "GET", "/api/state", None).unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["runtime"]["port"], port);
    assert_eq!(body["job"]["state"], "idle");
    let (status, body) = http(port, "evil.example", "GET", "/api/state", None).unwrap();
    assert_eq!((status, body["error"]["code"].as_str()), (403, Some("bad_host")));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_port_falls_back_to_the_next_free_one() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().port();
    let (listener, used) = bind_with_fallback(busy).await.unwrap();
    assert_ne!(used, busy);
    assert!((busy + 1..=busy + 20).contains(&used), "the next free port after {busy}, got {used}");
    drop(listener);

    let (_dir, ws) = workspace();
    let server = start(ws, ServerOptions { preferred_port: busy, ollama: None }).await.unwrap();
    assert!((busy + 1..=busy + 20).contains(&server.port()));
    let (status, body) = http(server.port(), &local(server.port()), "GET", "/api/state", None).unwrap();
    assert_eq!((status, body["runtime"]["port"].as_u64()), (200, Some(u64::from(server.port()))));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn binding_only_ever_uses_the_loopback_address() {
    let (listener, _) = bind_with_fallback(0).await.unwrap();
    assert!(listener.local_addr().unwrap().ip().is_loopback());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_port_moves_the_listener() {
    let (_dir, ws) = workspace();
    let server = start(ws.clone(), ServerOptions::default()).await.unwrap();
    let old = server.port();
    let new = loop {
        let p = free_port();
        if p >= 1024 && p != old {
            break p;
        }
    };

    let (status, body) = http(old, &local(old), "PUT", "/api/settings/port", Some(&json!({"port": new}))).unwrap();
    assert_eq!((status, body["restart"].as_bool()), (200, Some(true)), "the answer is delivered before the move");

    wait_for(|| server.port() == new, "the listener to move");
    wait_for(|| http(new, &local(new), "GET", "/api/state", None).is_ok_and(|(s, _)| s == 200), "the new port to answer");
    let (_, state) = http(new, &local(new), "GET", "/api/state", None).unwrap();
    assert_eq!(state["runtime"]["port"], new);
    assert_eq!(state["settings"]["port"], new);
    assert_eq!(state["runtime"]["port_differs"], false);

    // The old port no longer answers, and the guard follows the new port.
    wait_for(|| http(old, &local(old), "GET", "/api/state", None).is_err(), "the old port to close");
    let (status, body) = http(new, &local(old), "GET", "/api/state", None).unwrap();
    assert_eq!((status, body["error"]["code"].as_str()), (403, Some("bad_host")));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_stops_listening() {
    let (_dir, ws) = workspace();
    let server = start(ws, ServerOptions::default()).await.unwrap();
    let port = server.port();
    assert!(http(port, &local(port), "GET", "/api/state", None).is_ok());
    server.shutdown().await;
    wait_for(|| http(port, &local(port), "GET", "/api/state", None).is_err(), "the port to close");
}

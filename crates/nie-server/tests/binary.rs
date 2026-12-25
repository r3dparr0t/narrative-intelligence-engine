//! The `nie` program itself: it starts, prints its address, answers, and stops cleanly.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use tempfile::tempdir;

const NIE: &str = env!("CARGO_BIN_EXE_nie");

fn get_state(port: u16) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(stream, "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, text.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}

#[test]
fn help_prints_the_options_and_exits_cleanly() {
    let output = Command::new(NIE).arg("--help").output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    for option in ["--data-dir", "--port", "--no-browser", "--help"] {
        assert!(text.contains(option), "{option} is documented");
    }
}

#[test]
fn bad_options_exit_with_code_two_and_a_message() {
    for args in [vec!["--frobnicate"], vec!["--port", "abc"], vec!["--port"], vec!["--data-dir"]] {
        let output = Command::new(NIE).args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).trim().is_empty(), "{args:?} explains itself");
    }
}

#[test]
fn it_starts_prints_its_address_answers_and_stops_on_interrupt() {
    let dir = tempdir().unwrap();
    let mut child = Command::new(NIE)
        .args(["--no-browser", "--port", "0", "--data-dir"])
        .arg(dir.path().join("data"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });

    let first = receiver.recv_timeout(Duration::from_secs(15)).expect("the program prints its address");
    let url = first.strip_prefix("NIE is running at ").unwrap_or_else(|| panic!("unexpected first line: {first}"));
    let port: u16 = url.trim_end_matches('/').rsplit(':').next().unwrap().parse().unwrap();

    let (status, body) = get_state(port);
    assert_eq!(status, 200);
    assert!(body.contains("\"job\""), "{body}");

    #[cfg(unix)]
    {
        let killed = Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
        assert!(killed.success());
        let exit = child.wait().unwrap();
        assert!(exit.success(), "an interrupt is a clean stop");
        let rest: Vec<String> = receiver.try_iter().collect();
        assert!(rest.iter().any(|l| l.contains("Stopping")), "{rest:?}");
        assert!(TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().unwrap(), Duration::from_millis(500)).is_err());
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

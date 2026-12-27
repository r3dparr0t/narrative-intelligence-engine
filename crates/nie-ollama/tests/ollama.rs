//! Address handling and discovery, against a tiny fake Ollama built on std::net.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use nie_ollama::{
    candidate_addresses, discover, is_loopback, list_models, normalize_address, AddressError,
    Discovery, OllamaError, Timeouts,
};

// ---- addresses ------------------------------------------------------------------------

#[test]
fn address_normalization_accepts_common_spellings() {
    for (input, expected) in [
        ("127.0.0.1:11434", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/", "http://127.0.0.1:11434"),
        ("  localhost  ", "http://localhost:11434"),
        ("HTTP://LocalHost:8080", "http://localhost:8080"),
        ("192.168.1.20", "http://192.168.1.20:11434"),
        ("my-box.local:9000", "http://my-box.local:9000"),
        ("[::1]:11434", "http://[::1]:11434"),
        ("[::1]", "http://[::1]:11434"),
        // OLLAMA_HOST says where Ollama *listens*; 0.0.0.0 is not a place to connect to.
        ("0.0.0.0", "http://127.0.0.1:11434"),
        ("0.0.0.0:11500", "http://127.0.0.1:11500"),
    ] {
        assert_eq!(normalize_address(input).as_deref(), Ok(expected), "input {input:?}");
    }
}

#[test]
fn address_normalization_rejects_bad_input() {
    assert_eq!(normalize_address(""), Err(AddressError::Empty));
    assert_eq!(normalize_address("   "), Err(AddressError::Empty));
    assert!(matches!(normalize_address("https://example.com"), Err(AddressError::UnsupportedScheme(s)) if s == "https"));
    assert!(matches!(normalize_address("ftp://example.com"), Err(AddressError::UnsupportedScheme(_))));
    assert!(matches!(normalize_address("host:0"), Err(AddressError::BadPort(_))));
    assert!(matches!(normalize_address("host:70000"), Err(AddressError::BadPort(_))));
    assert!(matches!(normalize_address("host:abc"), Err(AddressError::BadPort(_))));
    assert!(matches!(normalize_address("host:"), Err(AddressError::BadPort(_))));
    assert!(matches!(normalize_address(":11434"), Err(AddressError::BadHost(_))));
    assert!(matches!(normalize_address("ho st"), Err(AddressError::BadHost(_))));
    assert!(matches!(normalize_address("::1"), Err(AddressError::BadHost(_) | AddressError::BadPort(_))));
    for extra in ["http://host:1/api", "host/path", "host?x=1", "host#frag", "user:pw@host"] {
        assert!(matches!(normalize_address(extra), Err(AddressError::ExtraParts(_))), "input {extra:?}");
    }
}

#[test]
fn loopback_detection() {
    for yes in ["127.0.0.1", "127.0.0.1:11434", "http://127.9.9.9:1", "localhost", "LOCALHOST:5", "[::1]", "0.0.0.0:11434"] {
        assert!(is_loopback(yes), "{yes}");
    }
    for no in ["192.168.1.20", "10.0.0.5:11434", "example.com", "my-box.local", "[2001:db8::1]", "", "https://localhost", "not a host"] {
        assert!(!is_loopback(no), "{no}");
    }
}

#[test]
fn candidates_are_ordered_and_deduplicated() {
    // The configured address first, then OLLAMA_HOST, then the defaults; duplicates removed.
    assert_eq!(
        candidate_addresses(Some("10.0.0.5"), Some("0.0.0.0:11434")),
        vec![
            "http://10.0.0.5:11434",
            "http://127.0.0.1:11434",
            "http://localhost:11434",
        ]
    );
    assert_eq!(
        candidate_addresses(None, None),
        vec!["http://127.0.0.1:11434", "http://localhost:11434"]
    );
    // Spelling variants of the same address count once; invalid entries are skipped.
    assert_eq!(
        candidate_addresses(Some("localhost"), Some("http://localhost:11434/")),
        vec!["http://localhost:11434", "http://127.0.0.1:11434"]
    );
    assert_eq!(
        candidate_addresses(Some("https://nope"), Some("::::")),
        vec!["http://127.0.0.1:11434", "http://localhost:11434"]
    );
}

// ---- fake Ollama ----------------------------------------------------------------------

/// Serve `connections` requests on a free loopback port, answering each with `respond`.
/// Returns the address in `http://127.0.0.1:port` form.
fn serve(connections: usize, respond: impl Fn(&str) -> Vec<u8> + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for _ in 0..connections {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buffer[..n]),
                }
            }
            let line = String::from_utf8_lossy(&request).lines().next().unwrap_or("").to_string();
            let _ = stream.write_all(&respond(&line));
            let _ = stream.flush();
        }
    });
    address
}

fn http(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn chunked(body: &str) -> Vec<u8> {
    let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for part in body.as_bytes().chunks(7) {
        out.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
        out.extend_from_slice(part);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

const TAGS: &str = r#"{"models":[
  {"name":"zeta:latest","model":"zeta:latest","modified_at":"2026-01-02T10:00:00Z","size":2019393189,
   "details":{"family":"llama","parameter_size":"3.2B","quantization_level":"Q4_K_M"}},
  {"name":"alpha:7b","size":4100000000},
  {"model":"only-model-field:1b"}
]}"#;

fn fast() -> Timeouts {
    Timeouts { connect: Duration::from_millis(500), read: Duration::from_millis(500) }
}

fn closed_port_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    address
}

#[test]
fn models_are_listed_with_sizes_and_sorted() {
    let address = serve(1, |request| {
        assert_eq!(request, "GET /api/tags HTTP/1.1");
        http("200 OK", TAGS)
    });
    let models = list_models(&address, &fast()).unwrap();
    let names: Vec<_> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, vec!["alpha:7b", "only-model-field:1b", "zeta:latest"]);
    let zeta = models.iter().find(|m| m.name == "zeta:latest").unwrap();
    assert_eq!(zeta.size_bytes, Some(2_019_393_189));
    assert_eq!(zeta.parameter_size.as_deref(), Some("3.2B"));
    assert_eq!(zeta.quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(zeta.family.as_deref(), Some("llama"));
    assert_eq!(zeta.modified_at.as_deref(), Some("2026-01-02T10:00:00Z"));
    let alpha = models.iter().find(|m| m.name == "alpha:7b").unwrap();
    assert_eq!((alpha.size_bytes, alpha.family.clone()), (Some(4_100_000_000), None));
}

#[test]
fn a_chunked_answer_is_decoded() {
    let address = serve(1, |_| chunked(TAGS));
    assert_eq!(list_models(&address, &fast()).unwrap().len(), 3);
}

#[test]
fn an_answer_without_content_length_is_read_until_the_connection_closes() {
    let address = serve(1, |_| format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{TAGS}").into_bytes());
    assert_eq!(list_models(&address, &fast()).unwrap().len(), 3);
}

#[test]
fn an_empty_model_list_is_not_an_error() {
    let address = serve(1, |_| http("200 OK", r#"{"models":[]}"#));
    assert_eq!(list_models(&address, &fast()), Ok(vec![]));
}

#[test]
fn an_unreachable_address_is_reported_as_such() {
    assert_eq!(list_models(&closed_port_address(), &fast()), Err(OllamaError::Refused));
}

#[test]
fn a_slow_server_times_out() {
    let address = serve(1, |_| {
        thread::sleep(Duration::from_millis(1500));
        http("200 OK", TAGS)
    });
    let started = Instant::now();
    let result = list_models(&address, &Timeouts { connect: Duration::from_millis(500), read: Duration::from_millis(300) });
    assert_eq!(result, Err(OllamaError::TimedOut));
    assert!(started.elapsed() < Duration::from_millis(1400), "the timeout must cut the wait short: {:?}", started.elapsed());
}

#[test]
fn a_server_that_trickles_bytes_cannot_stretch_the_deadline() {
    // Each read succeeds quickly, but the whole answer is bounded by the read timeout.
    let address = serve(1, |_| Vec::new());
    drop(address);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n");
            for _ in 0..40 {
                if stream.write_all(b"{").is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    });
    let started = Instant::now();
    let result = list_models(&address, &Timeouts { connect: Duration::from_millis(500), read: Duration::from_millis(400) });
    assert_eq!(result, Err(OllamaError::TimedOut));
    assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
}

#[test]
fn an_http_error_is_reported_with_its_status() {
    let address = serve(1, |_| http("500 Internal Server Error", "boom"));
    assert_eq!(list_models(&address, &fast()), Err(OllamaError::Http { status: 500 }));
    let address = serve(1, |_| http("404 Not Found", "{}"));
    assert_eq!(list_models(&address, &fast()), Err(OllamaError::Http { status: 404 }));
}

#[test]
fn a_malformed_response_is_reported() {
    for body in ["not json at all", "{}", r#"{"models":"nope"}"#, r#"{"models":[1,2]}"#, r#"{"models":[{"size":1}]}"#] {
        let address = serve(1, move |_| http("200 OK", body));
        assert!(
            matches!(list_models(&address, &fast()), Err(OllamaError::Malformed(_))),
            "body {body:?} must be Malformed"
        );
    }
    // Something that is not HTTP at all.
    let address = serve(1, |_| b"SSH-2.0-OpenSSH\r\n".to_vec());
    assert!(matches!(list_models(&address, &fast()), Err(OllamaError::Malformed(_))));
    // An answer that is far too large.
    let address = serve(1, |_| {
        let mut out = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        out.extend(std::iter::repeat(b'x').take(9 * 1024 * 1024));
        out
    });
    match list_models(&address, &Timeouts { connect: Duration::from_secs(1), read: Duration::from_secs(5) }) {
        Err(OllamaError::Malformed(reason)) => assert!(reason.contains("too large"), "{reason}"),
        other => panic!("an oversized answer must be refused as too large, got {other:?}"),
    }
}

#[test]
fn an_address_that_is_not_http_ollama_cannot_be_listed() {
    assert!(matches!(list_models("https://example.com", &fast()), Err(OllamaError::Network(_))));
    assert!(matches!(list_models("", &fast()), Err(OllamaError::Network(_))));
}

#[test]
fn discovery_returns_the_first_working_address_and_what_failed_before_it() {
    let dead = closed_port_address();
    let broken = serve(1, |_| http("503 Service Unavailable", ""));
    let good = serve(1, |_| http("200 OK", TAGS));
    let never_tried = serve(1, |_| http("200 OK", r#"{"models":[]}"#));
    match discover(&[dead.clone(), broken.clone(), good.clone(), never_tried], &fast()) {
        Discovery::Found { address, models, failed_before } => {
            assert_eq!(address, good);
            assert_eq!(models.len(), 3);
            assert_eq!(failed_before.len(), 2);
            assert_eq!((failed_before[0].address.as_str(), &failed_before[0].error), (dead.as_str(), &OllamaError::Refused));
            assert_eq!((failed_before[1].address.as_str(), &failed_before[1].error), (broken.as_str(), &OllamaError::Http { status: 503 }));
        }
        other => panic!("expected Found, got {other:?}"),
    }
}

#[test]
fn discovery_finds_an_ollama_with_no_models_installed() {
    let address = serve(1, |_| http("200 OK", r#"{"models":[]}"#));
    match discover(&[address.clone()], &fast()) {
        Discovery::Found { address: found, models, failed_before } => {
            assert_eq!(found, address);
            assert!(models.is_empty() && failed_before.is_empty());
        }
        other => panic!("an Ollama without models is still found: {other:?}"),
    }
}

#[test]
fn discovery_reports_every_address_tried_when_none_answers() {
    let first = closed_port_address();
    let second = serve(1, |_| http("500 Internal Server Error", ""));
    let third = serve(1, |_| b"garbage".to_vec());
    match discover(&[first.clone(), second.clone(), third.clone()], &fast()) {
        Discovery::NotFound { attempts } => {
            let seen: Vec<_> = attempts.iter().map(|a| a.address.clone()).collect();
            assert_eq!(seen, vec![first, second, third]);
            assert_eq!(attempts[0].error, OllamaError::Refused);
            assert_eq!(attempts[1].error, OllamaError::Http { status: 500 });
            assert!(matches!(attempts[2].error, OllamaError::Malformed(_)));
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
    assert!(matches!(discover(&[], &fast()), Discovery::NotFound { attempts } if attempts.is_empty()));
}

#[test]
fn a_connection_to_a_stream_helper_is_not_leaked() {
    // Smoke test for the helpers themselves: a plain TCP connect to the fake works once.
    let address = serve(1, |_| http("200 OK", r#"{"models":[]}"#));
    let host = address.trim_start_matches("http://");
    assert!(TcpStream::connect(host).is_ok());
}

// ---- generate (DEC-023) -----------------------------------------------------------------

/// Serve one generate request, capturing its body, answering `body`.
fn serve_generate(body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        let mut total = None;
        loop {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    request.extend_from_slice(&buffer[..n]);
                    if total.is_none() {
                        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                            total = head
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .map(|len| end + 4 + len);
                        }
                    }
                    if total.is_some_and(|total| request.len() >= total) {
                        break;
                    }
                }
            }
        }
        let _ = sender.send(String::from_utf8_lossy(&request).into_owned());
        let _ = stream.write_all(&http("200 OK", body));
        let _ = stream.flush();
    });
    (address, receiver)
}

#[test]
fn generate_asks_for_json_at_temperature_zero_and_returns_the_response() {
    let (address, request) = serve_generate(r#"{"response":"{\"entities\":[]}","done":true}"#);
    let answer = nie_ollama::generate(&address, "fake-model", "متن یادداشت", &fast()).unwrap();
    assert_eq!(answer, r#"{"entities":[]}"#);
    let request = request.recv().unwrap();
    assert!(
        request.starts_with("POST /api/generate HTTP/1.1"),
        "{request}"
    );
    assert!(request.contains(r#""model":"fake-model""#), "{request}");
    assert!(request.contains(r#""stream":false"#), "{request}");
    assert!(request.contains(r#""format":"json""#), "{request}");
    assert!(request.contains(r#""temperature":0"#), "{request}");
}

#[test]
fn generate_tells_an_http_error_from_a_malformed_answer() {
    let address = serve(1, |_| {
        http("404 Not Found", r#"{"error":"model not found"}"#)
    });
    assert_eq!(
        nie_ollama::generate(&address, "missing", "text", &fast()),
        Err(OllamaError::Http { status: 404 })
    );
    let (address, _) = serve_generate(r#"{"done":true}"#);
    assert!(matches!(
        nie_ollama::generate(&address, "fake", "text", &fast()),
        Err(OllamaError::Malformed(_))
    ));
}

// ---- embed (DEC-025) --------------------------------------------------------------------

#[test]
fn embed_sends_a_batch_and_returns_one_vector_per_input() {
    let (address, request) = serve_generate(
        r#"{"model":"fake-embed","embeddings":[[1.0,0.0,0.5],[0.0,1.0,-0.5]],"done":true}"#,
    );
    let vectors =
        nie_ollama::embed(&address, "fake-embed", &["سایهٔ خط‌خطی", "کتاب"], &fast()).unwrap();
    assert_eq!(vectors, vec![vec![1.0, 0.0, 0.5], vec![0.0, 1.0, -0.5]]);
    let request = request.recv().unwrap();
    assert!(request.starts_with("POST /api/embed HTTP/1.1"), "{request}");
    assert!(request.contains(r#""model":"fake-embed""#), "{request}");
    assert!(request.contains(r#""input":["#), "{request}");
    assert!(request.contains("سایهٔ خط‌خطی"), "{request}");
}

#[test]
fn embed_tells_an_http_error_from_a_malformed_answer() {
    let address = serve(1, |_| {
        http("404 Not Found", r#"{"error":"model not found"}"#)
    });
    assert_eq!(
        nie_ollama::embed(&address, "missing", &["text"], &fast()),
        Err(OllamaError::Http { status: 404 })
    );
    // No embeddings array at all.
    let (address, _) = serve_generate(r#"{"done":true}"#);
    assert!(matches!(
        nie_ollama::embed(&address, "fake", &["text"], &fast()),
        Err(OllamaError::Malformed(_))
    ));
    // Fewer vectors than inputs: never guess which input a vector belongs to.
    let (address, _) = serve_generate(r#"{"embeddings":[[1.0,0.0]]}"#);
    assert!(matches!(
        nie_ollama::embed(&address, "fake", &["one", "two"], &fast()),
        Err(OllamaError::Malformed(_))
    ));
    // Ragged dimensions in one answer.
    let (address, _) = serve_generate(r#"{"embeddings":[[1.0,0.0],[1.0]]}"#);
    assert!(matches!(
        nie_ollama::embed(&address, "fake", &["one", "two"], &fast()),
        Err(OllamaError::Malformed(_))
    ));
}

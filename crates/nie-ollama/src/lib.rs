//! # nie-ollama
//!
//! Finds a local [Ollama](https://ollama.com), lists its models
//! (PRODUCT_REQUIREMENTS UI-4), asks a chosen model to generate text
//! (entity/relation extraction, DEC-023), and asks a chosen embedding
//! model for vectors (semantic retrieval, DEC-025).
//!
//! Every call has timeouts, and failure is never confused with "no models": a refused
//! connection, a timeout, an HTTP error status and a malformed answer are different errors, and
//! an empty model list is a success. Only plain `http` is supported.

#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Where Ollama listens by default.
pub const DEFAULT_ADDRESS: &str = "http://127.0.0.1:11434";

/// Why an address could not be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    /// Nothing was given.
    #[error("the address is empty")]
    Empty,
    /// Only `http` is supported.
    #[error("only http addresses are supported, not {0}")]
    UnsupportedScheme(String),
    /// The host part is missing or contains characters a host cannot have.
    #[error("the host is not valid: {0}")]
    BadHost(String),
    /// The port is not a number from 1 to 65535.
    #[error("the port is not valid: {0}")]
    BadPort(String),
    /// A path, query, fragment or credentials were given.
    #[error("the address must be only a host and a port: {0}")]
    ExtraParts(String),
}

/// Why asking an Ollama for its models failed. Each case is different on purpose.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OllamaError {
    /// Nothing is listening at the address.
    #[error("connection refused")]
    Refused,
    /// The connection or the answer took too long.
    #[error("timed out")]
    TimedOut,
    /// The server answered with an HTTP error status.
    #[error("HTTP status {status}")]
    Http {
        /// The status code.
        status: u16,
    },
    /// The server answered, but not with a model list.
    #[error("malformed answer: {0}")]
    Malformed(String),
    /// Another network failure (unknown host, reset, ...).
    #[error("network error: {0}")]
    Network(String),
}

/// Connection and read timeouts for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Time allowed to connect.
    pub connect: Duration,
    /// Time allowed to read the answer.
    pub read: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(2),
            read: Duration::from_secs(5),
        }
    }
}

/// One installed model, as much as Ollama says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OllamaModel {
    /// The name used to select it, for example `llama3.2:3b`.
    pub name: String,
    /// Size on disk in bytes.
    pub size_bytes: Option<u64>,
    /// Parameter count as Ollama words it, for example `3.2B`.
    pub parameter_size: Option<String>,
    /// Quantization level, for example `Q4_K_M`.
    pub quantization: Option<String>,
    /// Model family, for example `llama`.
    pub family: Option<String>,
    /// When it was last modified, as Ollama words it.
    pub modified_at: Option<String>,
}

/// One address that was tried and why it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The normalized address.
    pub address: String,
    /// Why it failed.
    pub error: OllamaError,
}

/// The result of looking for Ollama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// An address answered with a model list (possibly empty).
    Found {
        /// The address that answered.
        address: String,
        /// The installed models, sorted by name.
        models: Vec<OllamaModel>,
        /// Addresses tried before it that failed.
        failed_before: Vec<Attempt>,
    },
    /// No address answered.
    NotFound {
        /// Every address tried, in order, with its failure.
        attempts: Vec<Attempt>,
    },
}

/// The largest answer that is read. A model list is a few kilobytes.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// Turn the many ways people write an Ollama address into `http://host:port`.
///
/// Accepts `host`, `host:port`, `http://host:port` and the `0.0.0.0` form that `OLLAMA_HOST`
/// uses to *listen* (which is not a place to connect to, so it becomes `127.0.0.1`). The default
/// port is 11434. Anything else (https, paths, credentials) is refused.
pub fn normalize_address(input: &str) -> Result<String, AddressError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(AddressError::Empty);
    }
    let (scheme, rest) = match text.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_string(), text),
    };
    if scheme != "http" {
        return Err(AddressError::UnsupportedScheme(scheme));
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.contains(['/', '?', '#', '@']) {
        return Err(AddressError::ExtraParts(text.to_string()));
    }

    let (host, port_text): (&str, Option<&str>) = if rest.starts_with('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| AddressError::BadHost(rest.to_string()))?;
        let host = &rest[..=end];
        match &rest[end + 1..] {
            "" => (host, None),
            after if after.starts_with(':') => (host, Some(&after[1..])),
            _ => return Err(AddressError::BadHost(rest.to_string())),
        }
    } else {
        match rest.rsplit_once(':') {
            Some((host, _)) if host.contains(':') => {
                return Err(AddressError::BadHost(rest.to_string()));
            }
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        }
    };

    let host = if host.starts_with('[') {
        let inner = &host[1..host.len() - 1];
        let ip: Ipv6Addr = inner
            .parse()
            .map_err(|_| AddressError::BadHost(host.to_string()))?;
        if ip.is_unspecified() {
            "[::1]".to_string()
        } else {
            format!("[{ip}]")
        }
    } else {
        let valid = !host.is_empty()
            && !host.starts_with(['-', '.'])
            && !host.ends_with(['-', '.'])
            && !host.contains("..")
            && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
        if !valid {
            return Err(AddressError::BadHost(host.to_string()));
        }
        let lower = host.to_ascii_lowercase();
        if lower == "0.0.0.0" {
            "127.0.0.1".to_string()
        } else {
            lower
        }
    };

    let port = match port_text {
        None => 11434,
        Some(text) => text
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| AddressError::BadPort(text.to_string()))?,
    };
    Ok(format!("http://{host}:{port}"))
}

/// Split a normalized `http://host:port` into its host (brackets kept) and port.
fn split_normalized(address: &str) -> Option<(String, u16)> {
    let rest = address.strip_prefix("http://")?;
    let (host, port) = rest.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

/// Whether the address points at this machine (`localhost`, `127.x.x.x`, `::1`).
/// An address that cannot be normalized is not loopback.
pub fn is_loopback(address: &str) -> bool {
    let Ok(normalized) = normalize_address(address) else {
        return false;
    };
    let Some((host, _)) = split_normalized(&normalized) else {
        return false;
    };
    if host == "localhost" {
        return true;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return inner.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback());
    }
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

/// The addresses to try, in order: the configured one, `OLLAMA_HOST`, the default, `localhost`.
/// Invalid entries are skipped and duplicates removed.
pub fn candidate_addresses(configured: Option<&str>, env_host: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in [configured, env_host, Some(DEFAULT_ADDRESS), Some("http://localhost:11434")]
        .into_iter()
        .flatten()
    {
        if let Ok(address) = normalize_address(raw) {
            if !out.contains(&address) {
                out.push(address);
            }
        }
    }
    out
}

fn map_io(error: &std::io::Error) -> OllamaError {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused => OllamaError::Refused,
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => OllamaError::TimedOut,
        _ => OllamaError::Network(error.to_string()),
    }
}

/// Resolve a host name without letting a slow resolver stall the caller.
fn resolve(host: &str, port: u16, limit: Duration) -> Result<Vec<SocketAddr>, OllamaError> {
    let name = host.trim_start_matches('[').trim_end_matches(']').to_string();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(
            (name.as_str(), port)
                .to_socket_addrs()
                .map(|addresses| addresses.collect::<Vec<_>>()),
        );
    });
    match receiver.recv_timeout(limit) {
        Ok(Ok(addresses)) if !addresses.is_empty() => Ok(addresses),
        Ok(Ok(_)) => Err(OllamaError::Network("the host name has no address".into())),
        Ok(Err(error)) => Err(OllamaError::Network(error.to_string())),
        Err(_) => Err(OllamaError::TimedOut),
    }
}

/// Whether the bytes read so far hold a complete HTTP answer, so reading can stop without
/// waiting for the server to close the connection.
fn answer_is_complete(buffer: &[u8]) -> bool {
    let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
    let body = &buffer[end + 4..];
    if head.contains("transfer-encoding: chunked") {
        return body.ends_with(b"0\r\n\r\n");
    }
    head.lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .is_some_and(|length| body.len() >= length)
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("a chunk size line is incomplete")?;
        let size_text = String::from_utf8_lossy(&body[..line_end]);
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| "a chunk size is not hexadecimal")?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if body.len() < size + 2 {
            return Err("a chunk is cut short".into());
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

/// One HTTP request against a normalized address; returns the body of a
/// 2xx answer. `body` is sent as JSON when present.
fn request(
    address: &str,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    timeouts: &Timeouts,
) -> Result<Vec<u8>, OllamaError> {
    let (host, port) = split_normalized(address)
        .ok_or_else(|| OllamaError::Network(format!("not a usable address: {address}")))?;
    let addresses = resolve(&host, port, timeouts.connect)?;
    let mut failure = OllamaError::Network("no address to connect to".into());
    let mut connected = None;
    for candidate in addresses {
        match TcpStream::connect_timeout(&candidate, timeouts.connect) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(error) => failure = map_io(&error),
        }
    }
    let mut stream = connected.ok_or(failure)?;

    let deadline = Instant::now() + timeouts.read;
    stream
        .set_write_timeout(Some(timeouts.read))
        .map_err(|e| map_io(&e))?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: application/json\r\nUser-Agent: nie\r\nConnection: close\r\n"
    );
    if let Some(body) = body {
        request.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| map_io(&e))?;
    if let Some(body) = body {
        stream.write_all(body).map_err(|e| map_io(&e))?;
    }

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(OllamaError::TimedOut);
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|e| map_io(&e))?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                if buffer.len() > MAX_ANSWER {
                    return Err(OllamaError::Malformed("the answer is too large".into()));
                }
                if answer_is_complete(&buffer) {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(map_io(&error)),
        }
    }

    let end = buffer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| OllamaError::Malformed("the answer is not HTTP".into()))?;
    let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
    let mut status_line = head.lines().next().unwrap_or("").split_whitespace();
    if !status_line.next().is_some_and(|v| v.starts_with("HTTP/")) {
        return Err(OllamaError::Malformed("the answer is not HTTP".into()));
    }
    let status: u16 = status_line
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| OllamaError::Malformed("the status line has no status".into()))?;
    if !(200..300).contains(&status) {
        return Err(OllamaError::Http { status });
    }
    let body = &buffer[end + 4..];
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body).map_err(OllamaError::Malformed)
    } else {
        Ok(body.to_vec())
    }
}

fn parse_models(body: &[u8]) -> Result<Vec<OllamaModel>, OllamaError> {
    let malformed = |reason: &str| OllamaError::Malformed(reason.to_string());
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| OllamaError::Malformed(format!("not JSON: {e}")))?;
    let list = value
        .get("models")
        .and_then(|m| m.as_array())
        .ok_or_else(|| malformed("the answer has no `models` list"))?;
    let text = |value: &serde_json::Value, key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let mut models = Vec::with_capacity(list.len());
    for entry in list {
        if !entry.is_object() {
            return Err(malformed("a model entry is not an object"));
        }
        let name = text(entry, "name")
            .or_else(|| text(entry, "model"))
            .filter(|n| !n.is_empty())
            .ok_or_else(|| malformed("a model has no name"))?;
        let details = entry.get("details").cloned().unwrap_or(serde_json::Value::Null);
        models.push(OllamaModel {
            name,
            size_bytes: entry.get("size").and_then(|v| v.as_u64()),
            parameter_size: text(&details, "parameter_size"),
            quantization: text(&details, "quantization_level"),
            family: text(&details, "family"),
            modified_at: text(entry, "modified_at"),
        });
    }
    models.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(models)
}

/// Ask one Ollama for its installed models (`GET /api/tags`).
pub fn list_models(address: &str, timeouts: &Timeouts) -> Result<Vec<OllamaModel>, OllamaError> {
    let normalized =
        normalize_address(address).map_err(|e| OllamaError::Network(format!("not a usable address: {e}")))?;
    parse_models(&request(&normalized, "GET", "/api/tags", None, timeouts)?)
}

/// Try the candidates in order and return the first that answers with a model list.
pub fn discover(candidates: &[String], timeouts: &Timeouts) -> Discovery {
    let mut attempts = Vec::new();
    for candidate in candidates {
        let address = normalize_address(candidate).unwrap_or_else(|_| candidate.clone());
        match list_models(&address, timeouts) {
            Ok(models) => {
                return Discovery::Found {
                    address,
                    models,
                    failed_before: attempts,
                }
            }
            Err(error) => attempts.push(Attempt { address, error }),
        }
    }
    Discovery::NotFound { attempts }
}

/// Ask one Ollama model to generate text (`POST /api/generate`), asking
/// for JSON output at temperature 0: extraction wants the same answer
/// for the same text, not invention (DEC-023). The returned text is the
/// model's `response` field, untrusted — the caller validates it
/// against the source before storing anything. A model that is not
/// installed answers an HTTP error status, told apart from a refused
/// connection and from a malformed answer.
pub fn generate(
    address: &str,
    model: &str,
    prompt: &str,
    timeouts: &Timeouts,
) -> Result<String, OllamaError> {
    let normalized =
        normalize_address(address).map_err(|e| OllamaError::Network(format!("not a usable address: {e}")))?;
    let payload = serde_json::json!({
        "model": model,
        "prompt": prompt,
        "stream": false,
        "format": "json",
        "options": { "temperature": 0 },
    })
    .to_string();
    let body = request(
        &normalized,
        "POST",
        "/api/generate",
        Some(payload.as_bytes()),
        timeouts,
    )?;
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| OllamaError::Malformed(format!("not JSON: {e}")))?;
    value
        .get("response")
        .and_then(|response| response.as_str())
        .map(str::to_string)
        .ok_or_else(|| OllamaError::Malformed("the answer has no `response` text".to_string()))
}

/// Ask one Ollama embedding model for vectors (`POST /api/embed`, the
/// current batch API; the older `/api/embeddings` took one prompt at a
/// time and is not used). One vector per input, in input order. The
/// answer is validated before anything is returned: exactly as many
/// vectors as inputs, all of one non-zero dimension, every component a
/// finite number — a ragged or short answer is malformed, never
/// guessed at, because a vector attached to the wrong text would
/// silently corrupt the index (DEC-025). A model that is not installed
/// answers an HTTP error status, told apart from a refused connection
/// and from a malformed answer, as with [`generate`].
pub fn embed(
    address: &str,
    model: &str,
    inputs: &[&str],
    timeouts: &Timeouts,
) -> Result<Vec<Vec<f32>>, OllamaError> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let normalized = normalize_address(address)
        .map_err(|e| OllamaError::Network(format!("not a usable address: {e}")))?;
    let payload = serde_json::json!({
        "model": model,
        "input": inputs,
    })
    .to_string();
    let body = request(
        &normalized,
        "POST",
        "/api/embed",
        Some(payload.as_bytes()),
        timeouts,
    )?;
    let malformed = |reason: &str| OllamaError::Malformed(reason.to_string());
    let value: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| OllamaError::Malformed(format!("not JSON: {e}")))?;
    let list = value
        .get("embeddings")
        .and_then(|embeddings| embeddings.as_array())
        .ok_or_else(|| malformed("the answer has no `embeddings` list"))?;
    if list.len() != inputs.len() {
        return Err(malformed(
            "the answer does not hold one embedding per input",
        ));
    }
    let mut vectors = Vec::with_capacity(list.len());
    let mut dimension = None;
    for entry in list {
        let components = entry
            .as_array()
            .ok_or_else(|| malformed("an embedding is not a list of numbers"))?;
        if components.is_empty() {
            return Err(malformed("an embedding is empty"));
        }
        match dimension {
            None => dimension = Some(components.len()),
            Some(expected) if expected != components.len() => {
                return Err(malformed("the embeddings do not share one dimension"));
            }
            Some(_) => {}
        }
        let mut vector = Vec::with_capacity(components.len());
        for component in components {
            let number = component
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| malformed("an embedding component is not a finite number"))?;
            vector.push(number as f32);
        }
        vectors.push(vector);
    }
    Ok(vectors)
}

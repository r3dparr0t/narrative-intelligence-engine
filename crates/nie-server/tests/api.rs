//! The JSON API (PRODUCT_REQUIREMENTS UI-3, UI-4, UI-7, UI-9 to UI-14) and its guards against other
//! web pages reaching the local server. Requests go straight to the router, no network involved.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use nie_app::{AppConfig, JobOutcome, Workspace};
use nie_ollama::Timeouts;
use nie_server::{router, AppState, OllamaProbe};
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};
use tower::ServiceExt;

const PORT: u16 = 7878;

struct Fx {
    _dir: TempDir,
    base: PathBuf,
    ws: std::sync::Arc<Workspace>,
    state: AppState,
    app: Router,
}

impl Fx {
    fn new() -> Self {
        Self::with_probe(OllamaProbe {
            timeouts: Timeouts { connect: Duration::from_millis(300), read: Duration::from_millis(300) },
            env_host: None,
            fallback_addresses: vec![],
        })
    }

    fn with_probe(probe: OllamaProbe) -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let ws = std::sync::Arc::new(Workspace::open(AppConfig::new(base.join("data"))).unwrap());
        let state = AppState::new(ws.clone(), PORT).with_ollama(probe);
        let app = router(state.clone());
        Self { _dir: dir, base, ws, state, app }
    }

    fn vault(&self, name: &str, files: usize) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).unwrap();
        for i in 0..files {
            fs::write(path.join(format!("f{i}.md")), format!("# {name} {i}\n")).unwrap();
        }
        path
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.call_with(method, uri, Some("127.0.0.1:7878"), None, body).await
    }

    async fn call_with(&self, method: &str, uri: &str, host: Option<&str>, origin: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(host) = host {
            builder = builder.header("host", host);
        }
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        let request = match body {
            Some(value) => builder.header("content-type", "application/json").body(Body::from(value.to_string())).unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json)
    }
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

// ---- state ----------------------------------------------------------------------------

#[tokio::test]
async fn state_describes_defaults_before_anything_is_chosen() {
    let fx = Fx::new();
    let (status, body) = fx.call("GET", "/api/state", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["settings"]["language"], Value::Null);
    assert_eq!(body["settings"]["port"], 7878);
    assert_eq!(body["settings"]["ollama"]["model"], Value::Null);
    assert_eq!(body["vault"], Value::Null);
    assert_eq!(body["vaults"], json!([]));
    assert_eq!(body["job"]["state"], "idle");
    assert_eq!(body["locked"], false);
    assert_eq!(body["runtime"]["port"], 7878);
    assert_eq!(body["warning"], Value::Null);
}

// ---- guards ---------------------------------------------------------------------------

#[tokio::test]
async fn only_the_local_host_names_with_the_right_port_are_answered() {
    let fx = Fx::new();
    for host in ["127.0.0.1:7878", "localhost:7878", "LOCALHOST:7878", "[::1]:7878"] {
        let (status, _) = fx.call_with("GET", "/api/state", Some(host), None, None).await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
    // A DNS-rebinding page reaches the server under its own name: refused.
    for host in ["evil.example:7878", "127.0.0.1:9999", "localhost", "127.0.0.1", "0.0.0.0:7878", "10.0.0.5:7878", ""] {
        let (status, body) = fx.call_with("GET", "/api/state", Some(host), None, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        assert_eq!(error_code(&body), "bad_host");
    }
    let (status, body) = fx.call_with("GET", "/api/state", None, None, None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::FORBIDDEN, "bad_host"));
}

#[tokio::test]
async fn another_origin_cannot_change_anything() {
    let fx = Fx::new();
    let body = json!({"language": "fa"});
    for origin in ["https://evil.example", "http://evil.example:7878", "http://127.0.0.1:9999", "null"] {
        let (status, response) = fx.call_with("PUT", "/api/settings/language", Some("127.0.0.1:7878"), Some(origin), Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(error_code(&response), "bad_origin");
    }
    assert_eq!(fx.ws.settings().language, None, "nothing changed");
    // The page's own origin, and a tool that sends no Origin at all, are fine.
    for origin in [Some("http://127.0.0.1:7878"), Some("http://localhost:7878"), None] {
        let (status, _) = fx.call_with("PUT", "/api/settings/language", Some("127.0.0.1:7878"), origin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{origin:?}");
    }
    // Starting a job needs no body but is held to the same rule.
    let (status, response) = fx.call_with("POST", "/api/job/stop", Some("127.0.0.1:7878"), Some("https://evil.example"), None).await;
    assert_eq!((status, error_code(&response)), (StatusCode::FORBIDDEN, "bad_origin"));
}

#[tokio::test]
async fn a_body_must_be_json() {
    let fx = Fx::new();
    let request = Request::builder()
        .method("PUT")
        .uri("/api/settings/language")
        .header("host", "127.0.0.1:7878")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("language=fa"))
        .unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(fx.ws.settings().language, None);

    let request = Request::builder()
        .method("PUT")
        .uri("/api/settings/language")
        .header("host", "127.0.0.1:7878")
        .header("content-type", "application/json")
        .body(Body::from("{ not json"))
        .unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error_code(&body), "bad_request");
}

#[tokio::test]
async fn unknown_routes_and_methods_answer_in_json() {
    let fx = Fx::new();
    let (status, body) = fx.call("GET", "/api/nope", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::NOT_FOUND, "not_found"));
    let (status, body) = fx.call("DELETE", "/api/state", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed"));
}

// ---- settings -------------------------------------------------------------------------

#[tokio::test]
async fn settings_can_be_changed_and_read_back() {
    let fx = Fx::new();
    let (status, body) = fx.call("PUT", "/api/settings/language", Some(json!({"language": "fa"}))).await;
    assert_eq!((status, &body["settings"]["language"]), (StatusCode::OK, &json!("fa")));
    let (_, body) = fx.call("PUT", "/api/settings/language", Some(json!({"language": "en"}))).await;
    assert_eq!(body["settings"]["language"], "en");
    let (_, body) = fx.call("PUT", "/api/settings/language", Some(json!({"language": null}))).await;
    assert_eq!(body["settings"]["language"], Value::Null);

    let (status, body) = fx.call("PUT", "/api/settings/ollama-model", Some(json!({"model": "llama3.2:3b"}))).await;
    assert_eq!((status, &body["settings"]["ollama"]["model"]), (StatusCode::OK, &json!("llama3.2:3b")));
    let (_, body) = fx.call("PUT", "/api/settings/ollama-address", Some(json!({"address": "localhost"}))).await;
    assert_eq!(body["settings"]["ollama"]["address"], "http://localhost:11434");

    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["settings"]["ollama"]["model"], "llama3.2:3b");
    assert_eq!(fx.ws.settings().ollama.model.as_deref(), Some("llama3.2:3b"));
}

#[tokio::test]
async fn invalid_values_are_a_400_with_the_field_and_change_nothing() {
    let fx = Fx::new();
    let cases = [
        ("/api/settings/language", json!({"language": "de"}), "language"),
        ("/api/settings/port", json!({"port": 80}), "port"),
        ("/api/settings/port", json!({"port": 70000}), "port"),
        ("/api/settings/ollama-model", json!({"model": "  "}), "ollama.model"),
        ("/api/settings/ollama-address", json!({"address": "https://x"}), "ollama.address"),
    ];
    for (uri, body, field) in cases {
        let (status, response) = fx.call("PUT", uri, Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}");
        assert_eq!(error_code(&response), "invalid");
        assert_eq!(response["error"]["field"], field);
    }
    for (uri, body) in [
        ("/api/settings/language", json!({})),
        ("/api/settings/language", json!({"language": 5})),
        ("/api/settings/port", json!({"port": "7878"})),
        ("/api/settings/port", json!({})),
        ("/api/settings/ollama-model", json!({"model": 3})),
    ] {
        let (status, response) = fx.call("PUT", uri, Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}");
        assert_eq!(error_code(&response), "bad_request");
    }
    assert_eq!(fx.ws.settings(), nie_app::Settings::default());
}

#[tokio::test]
async fn a_port_that_is_taken_is_refused_and_a_free_one_asks_for_a_restart() {
    let fx = Fx::new();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().port();
    let (status, body) = fx.call("PUT", "/api/settings/port", Some(json!({"port": busy}))).await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "port_in_use"));
    assert_eq!(fx.ws.settings().port, 7878, "nothing changed");

    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    if free >= 1024 {
        let (status, body) = fx.call("PUT", "/api/settings/port", Some(json!({"port": free}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((body["restart"].as_bool(), body["new_port"].as_u64()), (Some(true), Some(u64::from(free))));
        assert_eq!(fx.ws.settings().port, free);
    }
    // The port the server is already on is not "taken": it is unchanged.
    let fx2 = Fx::new();
    let (status, body) = fx2.call("PUT", "/api/settings/port", Some(json!({"port": 7878}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["restart"], false);
}

// ---- vault ----------------------------------------------------------------------------

#[tokio::test]
async fn the_vault_is_set_by_path_and_reported_with_its_folder() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 2);
    let (status, body) = fx.call("PUT", "/api/vault", Some(json!({"path": a.to_str().unwrap()}))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["vault"]["path"], a.to_str().unwrap());
    assert_eq!(state["vault"]["id"], body["settings"]["active_vault"]);
    assert_eq!(state["vaults"].as_array().unwrap().len(), 1);

    let (status, response) = fx.call("PUT", "/api/vault", Some(json!({"path": fx.base.join("missing").to_str().unwrap()}))).await;
    assert_eq!((status, error_code(&response)), (StatusCode::BAD_REQUEST, "not_a_directory"));
    let inside = fx.base.join("data").join("sneaky");
    fs::create_dir_all(&inside).unwrap();
    let (status, response) = fx.call("PUT", "/api/vault", Some(json!({"path": inside.to_str().unwrap()}))).await;
    assert_eq!((status, error_code(&response)), (StatusCode::BAD_REQUEST, "vault_overlaps_data"));
    let (status, response) = fx.call("PUT", "/api/vault", Some(json!({"path": ""}))).await;
    assert_eq!((status, error_code(&response)), (StatusCode::BAD_REQUEST, "bad_request"));
    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["vault"]["path"], a.to_str().unwrap(), "refused changes leave the vault as it was");
}

#[tokio::test]
async fn moved_is_refused_while_the_folder_exists() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.call("PUT", "/api/vault", Some(json!({"path": a.to_str().unwrap()}))).await;
    let elsewhere = fx.vault("elsewhere", 0);
    let (status, body) = fx.call("POST", "/api/vault/moved", Some(json!({"path": elsewhere.to_str().unwrap()}))).await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "folder_still_exists"));
    let moved = fx.base.join("vault-a-moved");
    fs::rename(&a, &moved).unwrap();
    let (status, _) = fx.call("POST", "/api/vault/moved", Some(json!({"path": moved.to_str().unwrap()}))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["vault"]["path"], moved.to_str().unwrap());
}

// ---- the lock -------------------------------------------------------------------------

#[tokio::test]
async fn every_setting_is_a_409_while_a_job_runs_and_the_state_says_locked() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.call("PUT", "/api/vault", Some(json!({"path": a.to_str().unwrap()}))).await;
    let id = fx.ws.settings().active_vault.unwrap();
    let _handle = fx.ws.jobs().begin(id).unwrap();

    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!((state["locked"].clone(), state["job"]["state"].clone()), (json!(true), json!("running")));

    let attempts = [
        ("/api/settings/language", json!({"language": "fa"})),
        ("/api/settings/port", json!({"port": 9400})),
        ("/api/settings/ollama-address", json!({"address": "localhost"})),
        ("/api/settings/ollama-model", json!({"model": "x"})),
        ("/api/vault", json!({"path": a.to_str().unwrap()})),
        ("/api/vault/moved", json!({"path": a.to_str().unwrap()})),
    ];
    for (uri, body) in attempts {
        let (status, response) = fx.call(if uri == "/api/vault/moved" { "POST" } else { "PUT" }, uri, Some(body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}");
        assert_eq!(error_code(&response), "locked", "{uri}");
        assert!(response["error"]["message"].as_str().unwrap().to_lowercase().contains("stop"), "{uri}");
    }
    assert_eq!(fx.ws.settings().language, None);
    assert_eq!(fx.ws.settings().port, 7878);

    // After the job ends the same request goes through.
    fx.ws.jobs().finish(JobOutcome::Stopped);
    let (status, _) = fx.call("PUT", "/api/settings/language", Some(json!({"language": "fa"}))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["locked"], false);
    assert_eq!(state["job"]["last_outcome"]["kind"], "stopped");
}

// ---- jobs -----------------------------------------------------------------------------

#[tokio::test]
async fn job_buttons_map_to_the_controller_with_clear_refusals() {
    let fx = Fx::new();
    let (status, body) = fx.call("POST", "/api/job/start", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "no_vault"));
    for (verb, code) in [("pause", "not_running"), ("resume", "not_running"), ("stop", "not_running")] {
        let (status, body) = fx.call("POST", &format!("/api/job/{verb}"), None).await;
        assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, code), "{verb}");
    }

    let a = fx.vault("vault-a", 30);
    fx.call("PUT", "/api/vault", Some(json!({"path": a.to_str().unwrap()}))).await;
    // Park a job deterministically, then drive it through the API.
    let id = fx.ws.settings().active_vault.unwrap();
    let handle = fx.ws.jobs().begin(id).unwrap();
    let (status, body) = fx.call("POST", "/api/job/start", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "already_running"));
    let (status, _) = fx.call("POST", "/api/job/pause", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, state) = fx.call("GET", "/api/state", None).await;
    assert_eq!(state["job"]["state"], "pausing");
    let (status, body) = fx.call("POST", "/api/job/resume", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["job"]["state"], "running");
    let (status, body) = fx.call("POST", "/api/job/resume", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "not_paused"));
    let (status, _) = fx.call("POST", "/api/job/stop", None).await;
    assert_eq!(status, StatusCode::OK);
    let _ = &handle;
    fx.ws.jobs().finish(JobOutcome::Stopped);
}

#[tokio::test]
async fn a_started_job_runs_to_the_end_and_the_state_reports_its_outcome() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 15);
    fx.call("PUT", "/api/vault", Some(json!({"path": a.to_str().unwrap()}))).await;
    let (status, body) = fx.call("POST", "/api/job/start", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["job"]["job_number"], 1);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, state) = fx.call("GET", "/api/state", None).await;
        if state["job"]["state"] == "idle" {
            let outcome = &state["job"]["last_outcome"];
            assert_eq!(outcome["kind"], "finished");
            assert_eq!(outcome["report"]["created"], 15);
            assert_eq!(outcome["stop_arrived_too_late"], false);
            break;
        }
        assert!(Instant::now() < deadline, "the job did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- folders --------------------------------------------------------------------------

#[tokio::test]
async fn the_folder_browser_lists_directory_names_only() {
    let fx = Fx::new();
    let root = fx.base.join("browse");
    fs::create_dir_all(root.join("zeta")).unwrap();
    fs::create_dir_all(root.join("Alpha")).unwrap();
    fs::create_dir_all(root.join(".hidden")).unwrap();
    fs::create_dir_all(root.join("روزهای زمینی")).unwrap();
    fs::write(root.join("secret.md"), "this file's content must never be listed").unwrap();
    fs::write(root.join("notes.txt"), "x").unwrap();

    let (status, body) = fx.call("GET", &format!("/api/folders?path={}", encode(root.to_str().unwrap())), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["path"], root.to_str().unwrap());
    assert_eq!(body["parent"], fx.base.to_str().unwrap());
    let names: Vec<&str> = body["folders"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec![".hidden", "Alpha", "zeta", "روزهای زمینی"], "directories only, sorted case-insensitively, files never");
    let hidden = body["folders"].as_array().unwrap().iter().find(|f| f["name"] == ".hidden").unwrap();
    assert_eq!(hidden["hidden"], true);
    assert!(!body.to_string().contains("secret"), "no file name or content is ever returned");
    assert!(!body.to_string().contains("notes.txt"));
}

#[tokio::test]
async fn the_folder_browser_starts_at_home_and_refuses_bad_paths() {
    let fx = Fx::new();
    let (status, body) = fx.call("GET", "/api/folders", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["path"].is_string() && body["folders"].is_array());
    assert!(body["home"].is_string());

    let missing = fx.base.join("nope");
    let (status, body) = fx.call("GET", &format!("/api/folders?path={}", encode(missing.to_str().unwrap())), None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::NOT_FOUND, "not_found"));
    let file = fx.base.join("a-file");
    fs::write(&file, "x").unwrap();
    let (status, body) = fx.call("GET", &format!("/api/folders?path={}", encode(file.to_str().unwrap())), None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::BAD_REQUEST, "not_a_directory"));
    let (status, body) = fx.call("GET", "/api/folders?path=relative/dir", None).await;
    assert_eq!((status, error_code(&body)), (StatusCode::BAD_REQUEST, "bad_request"));
    // `..` is resolved, not trusted: the answer carries the canonical path.
    let detour = format!("{}/browse/../", fx.base.to_str().unwrap());
    fs::create_dir_all(fx.base.join("browse")).unwrap();
    let (status, body) = fx.call("GET", &format!("/api/folders?path={}", encode(&detour)), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["path"], fx.base.to_str().unwrap());
}

/// Percent-encode everything that is not unreserved.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ---- ollama ---------------------------------------------------------------------------

fn fake_ollama(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for _ in 0..8 {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    address
}

const TAGS: &str = r#"{"models":[{"name":"zeta:latest","size":2000000000,"details":{"parameter_size":"3B","quantization_level":"Q4_K_M","family":"llama"}},{"name":"alpha:7b","size":4100000000}]}"#;

#[tokio::test]
async fn ollama_is_found_and_its_models_listed_with_the_active_one_marked() {
    let address = fake_ollama(TAGS);
    let fx = Fx::with_probe(OllamaProbe {
        timeouts: Timeouts { connect: Duration::from_millis(500), read: Duration::from_millis(500) },
        env_host: None,
        fallback_addresses: vec![],
    });
    fx.call("PUT", "/api/settings/ollama-address", Some(json!({"address": address}))).await;
    fx.call("PUT", "/api/settings/ollama-model", Some(json!({"model": "alpha:7b"}))).await;

    let (status, body) = fx.call("GET", "/api/ollama", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["found"], true);
    assert_eq!(body["address"], address);
    assert_eq!(body["loopback"], true);
    assert_eq!(body["privacy_warning"], false);
    let names: Vec<&str> = body["models"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["alpha:7b", "zeta:latest"]);
    assert_eq!(body["models"][1]["size_bytes"], 2_000_000_000u64);
    assert_eq!(body["models"][1]["parameter_size"], "3B");
    assert_eq!(body["active_model"], "alpha:7b");
    assert_eq!(body["active_model_installed"], true);
}

#[tokio::test]
async fn a_chosen_model_that_is_not_installed_is_reported_as_such() {
    let address = fake_ollama(TAGS);
    let fx = Fx::new();
    fx.call("PUT", "/api/settings/ollama-address", Some(json!({"address": address}))).await;
    fx.call("PUT", "/api/settings/ollama-model", Some(json!({"model": "gone:1b"}))).await;
    let (_, body) = fx.call("GET", "/api/ollama", None).await;
    assert_eq!((body["found"].clone(), body["active_model_installed"].clone()), (json!(true), json!(false)));
}

#[tokio::test]
async fn when_nothing_answers_every_address_tried_is_listed_with_its_reason() {
    let dead = {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", probe.local_addr().unwrap())
    };
    let fx = Fx::with_probe(OllamaProbe {
        timeouts: Timeouts { connect: Duration::from_millis(300), read: Duration::from_millis(300) },
        env_host: None,
        fallback_addresses: vec![],
    });
    fx.call("PUT", "/api/settings/ollama-address", Some(json!({"address": dead}))).await;
    let (status, body) = fx.call("GET", "/api/ollama", None).await;
    assert_eq!(status, StatusCode::OK, "not finding Ollama is an answer, not an error");
    assert_eq!(body["found"], false);
    let attempts = body["attempts"].as_array().unwrap();
    assert_eq!(attempts[0]["address"], dead);
    assert_eq!(attempts[0]["error"]["kind"], "refused");
    assert_eq!(body["models"], json!([]));
}

// ---- more guards and signals ----------------------------------------------------------

#[tokio::test]
async fn a_cross_site_request_is_refused_even_without_an_origin_header() {
    let fx = Fx::new();
    for site in ["cross-site", "same-site"] {
        let request = Request::builder()
            .method("PUT")
            .uri("/api/settings/language")
            .header("host", "127.0.0.1:7878")
            .header("sec-fetch-site", site)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"language":"fa"}"#))
            .unwrap();
        let response = fx.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{site}");
    }
    assert_eq!(fx.ws.settings().language, None);
    for site in ["same-origin", "none"] {
        let request = Request::builder()
            .method("PUT")
            .uri("/api/settings/language")
            .header("host", "127.0.0.1:7878")
            .header("sec-fetch-site", site)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"language":"fa"}"#))
            .unwrap();
        let response = fx.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{site}");
    }
}

#[tokio::test]
async fn changing_to_a_different_port_signals_a_restart_and_the_same_port_does_not() {
    let fx = Fx::new();
    let signal = fx.state.port_changed();
    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let (status, _) = fx.call("PUT", "/api/settings/port", Some(json!({"port": 7878}))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), signal.notified()).await.is_err(),
        "no restart is asked for when the port does not change"
    );
    if free >= 1024 {
        let (status, _) = fx.call("PUT", "/api/settings/port", Some(json!({"port": free}))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), signal.notified()).await.is_ok(),
            "the listener must be told to restart"
        );
    }
}

#[tokio::test]
async fn an_ollama_that_is_not_on_this_machine_raises_the_privacy_warning() {
    // A server listening on a non-loopback address of this machine, when there is one.
    let Some(lan_ip) = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("8.8.8.8:80").and_then(|_| s.local_addr()))
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
    else {
        return; // this machine has no network address to test with
    };
    let listener = TcpListener::bind((lan_ip, 0)).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TAGS}", TAGS.len());
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let fx = Fx::with_probe(OllamaProbe {
        timeouts: Timeouts { connect: Duration::from_millis(800), read: Duration::from_millis(800) },
        env_host: None,
        fallback_addresses: vec![],
    });
    fx.call("PUT", "/api/settings/ollama-address", Some(json!({"address": address}))).await;
    let (_, body) = fx.call("GET", "/api/ollama", None).await;
    assert_eq!(body["found"], true);
    assert_eq!(body["loopback"], false);
    assert_eq!(body["privacy_warning"], true, "note text would leave this machine");
}

#[tokio::test]
async fn the_page_itself_is_served_at_the_root() {
    let fx = Fx::new();
    let request = Request::builder().method("GET").uri("/").header("host", "127.0.0.1:7878").body(Body::empty()).unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response.headers().get("content-type").unwrap().to_str().unwrap().to_string();
    assert!(content_type.starts_with("text/html"), "{content_type}");
    // And it is guarded like everything else.
    let request = Request::builder().method("GET").uri("/").header("host", "evil.example:7878").body(Body::empty()).unwrap();
    assert_eq!(fx.app.clone().oneshot(request).await.unwrap().status(), StatusCode::FORBIDDEN);
}

// ---- search ---------------------------------------------------------------------------

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn search_finds_ingested_notes_with_exact_fragments() {
    let fx = Fx::new();
    // No vault yet: the same refusal as starting a job.
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={}", percent_encode("کتاب")), None)
        .await;
    assert_eq!((status, error_code(&body)), (StatusCode::CONFLICT, "no_vault"));
    // A missing query is a bad request, not an empty answer.
    let (status, _) = fx.call("GET", "/api/search", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let vault = fx.base.join("vault-fa");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("داستان.md"), "# كتاب\nاو ك\u{650}ت\u{640}\u{640}اب را خواند.\n").unwrap();
    fs::write(vault.join("دیگر.md"), "چیزی دیگر\n").unwrap();
    fx.call("PUT", "/api/vault", Some(json!({"path": vault.to_str().unwrap()}))).await;
    let (status, _) = fx.call("POST", "/api/job/start", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // Persian query, Arabic-script document: exact fragments come back.
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={}", percent_encode("کتاب")), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["documents_searched"], 2);
    let hits = body["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], "داستان.md");
    assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
    assert!(hits[0]["heading_boost"].as_f64().unwrap() > 0.0);
    let fragments: Vec<&str> = hits[0]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["fragment"].as_str().unwrap())
        .collect();
    assert!(fragments.contains(&"كتاب"), "{fragments:?}");
    assert!(fragments.contains(&"ك\u{650}ت\u{640}\u{640}اب"), "{fragments:?}");

    // Empty and unmatched queries are empty answers.
    for query in ["", "نبود"] {
        let (status, body) = fx
            .call("GET", &format!("/api/search?q={}", percent_encode(query)), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["hits"].as_array().unwrap().len(), 0, "query {query:?}");
    }
}

// ---- stories (DEC-018) ----------------------------------------------------------------

#[tokio::test]
async fn stories_can_be_created_listed_and_given_members() {
    let fx = Fx::new();
    let (status, body) = fx.call("GET", "/api/stories", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stories"], json!([]));

    // An empty label is invalid; the judgement gate needs a label and a human.
    let (status, body) = fx
        .call("POST", "/api/stories", Some(json!({"label": "  "})))
        .await;
    assert_eq!((status, error_code(&body)), (StatusCode::BAD_REQUEST, "invalid"));

    let (status, body) = fx
        .call(
            "POST",
            "/api/stories",
            Some(json!({"label": "کاتب", "decided_by": "منوچهر", "reason": "خودش است"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let story_id = body["story"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["story"]["label"], "کاتب");
    assert_eq!(body["story"]["memberships"], json!([]));

    // Ingest one note and attach it as the primary member.
    let vault = fx.base.join("vault-story");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("کاتب.md"), "# کاتب\nمتن داستان\n").unwrap();
    fx.call("PUT", "/api/vault", Some(json!({"path": vault.to_str().unwrap()}))).await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    let (_, search) = fx
        .call("GET", &format!("/api/search?q={}", percent_encode("کاتب")), None)
        .await;
    let document_id = search["hits"][0]["document_id"].as_str().unwrap().to_string();

    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{story_id}/memberships"),
            Some(json!({"document_id": document_id, "role": "primary", "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["membership"]["role"], "primary");
    assert_eq!(body["membership"]["document_id"], document_id);

    // Unregistered roles are refused (ST2), unknown stories are named.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{story_id}/memberships"),
            Some(json!({"document_id": document_id, "role": "hero"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (StatusCode::BAD_REQUEST, "invalid"));
    let (status, body) = fx
        .call(
            "POST",
            "/api/stories/00000000-0000-0000-0000-000000000099/memberships",
            Some(json!({"document_id": document_id, "role": "primary"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (StatusCode::NOT_FOUND, "unknown_story"));

    let (status, body) = fx.call("GET", "/api/stories", None).await;
    assert_eq!(status, StatusCode::OK);
    let stories = body["stories"].as_array().unwrap();
    assert_eq!(stories.len(), 1);
    assert_eq!(stories[0]["memberships"].as_array().unwrap().len(), 1);
    assert_eq!(stories[0]["merged_with"], json!([]));
}

// ---- continuity hypotheses (DEC-019) --------------------------------------------------

#[tokio::test]
async fn hypotheses_can_be_listed_accepted_and_rejected() {
    let fx = Fx::new();
    // No vault yet: the same refusal as search.
    let (status, body) = fx.call("GET", "/api/hypotheses", None).await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "no_vault")
    );

    // Ingest a note, delete it, ingest, bring the same bytes back, ingest:
    // a new document plus one pending revival hypothesis (DEC-001).
    let vault = fx.base.join("vault-continuity");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("کاتب.md"), "# کاتب\nمتن داستان\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;
    for step in 0..3 {
        fx.call("POST", "/api/job/start", None).await;
        assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
        match step {
            0 => fs::remove_file(vault.join("کاتب.md")).unwrap(),
            1 => fs::write(vault.join("کاتب.md"), "# کاتب\nمتن داستان\n").unwrap(),
            _ => {}
        }
    }

    let (status, body) = fx.call("GET", "/api/hypotheses", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hypotheses = body["hypotheses"].as_array().unwrap();
    assert_eq!(hypotheses.len(), 1);
    let hypothesis = &hypotheses[0];
    assert_eq!(hypothesis["kind"], "revival");
    assert_eq!(hypothesis["review_state"], "unreviewed");
    assert_eq!(hypothesis["from"]["path"], "کاتب.md");
    assert_eq!(hypothesis["from"]["state"], "tombstoned");
    assert_eq!(hypothesis["to"]["path"], "کاتب.md");
    assert_eq!(hypothesis["to"]["state"], "live");
    assert_ne!(
        hypothesis["from"]["document_id"],
        hypothesis["to"]["document_id"]
    );
    let id = hypothesis["id"].as_i64().unwrap();

    // An explicitly empty decided_by is invalid, never silently replaced.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/hypotheses/{id}/accept"),
            Some(json!({"decided_by": "  "})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );

    // Accept with a named judgement; the pending queue empties.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/hypotheses/{id}/accept"),
            Some(json!({"decided_by": "منوچهر", "reason": "خودش است"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["judgement"]["decision"], "accept");
    assert_eq!(body["judgement"]["decided_by"], "منوچهر");
    let (_, body) = fx.call("GET", "/api/hypotheses", None).await;
    assert_eq!(body["hypotheses"], json!([]));

    // The same decision again conflicts; changing it supersedes.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/hypotheses/{id}/accept"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "hypothesis_conflict")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/hypotheses/{id}/reject"),
            Some(json!({"reason": "نه، دیگری است"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["judgement"]["decision"], "reject");
    assert_eq!(body["judgement"]["decided_by"], "author");
    assert!(body["judgement"]["supersedes"].is_string());

    // state=all shows the history; unknown ids and states are named.
    let (status, body) = fx.call("GET", "/api/hypotheses?state=all", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hypotheses = body["hypotheses"].as_array().unwrap();
    assert_eq!(hypotheses.len(), 1);
    assert_eq!(hypotheses[0]["review_state"], "rejected");
    assert_eq!(hypotheses[0]["judgements"].as_array().unwrap().len(), 2);
    let (status, body) = fx
        .call("POST", "/api/hypotheses/9999/accept", Some(json!({})))
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_hypothesis")
    );
    let (status, body) = fx.call("GET", "/api/hypotheses?state=maybe", None).await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
}

#[tokio::test]
async fn search_can_be_filtered_to_a_story_and_annotates_memberships() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-story-search");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("کاتب.md"), "# کاتب\nکتاب روی میز بود.\n").unwrap();
    fs::write(vault.join("دیگر.md"), "کتاب دیگری هم هست.\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    let (_, body) = fx
        .call(
            "POST",
            "/api/stories",
            Some(json!({"label": "کاتب", "decided_by": "منوچهر"})),
        )
        .await;
    let story_id = body["story"]["id"].as_str().unwrap().to_string();
    let (_, search) = fx
        .call(
            "GET",
            &format!("/api/search?q={}", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(search["hits"].as_array().unwrap().len(), 2);
    let document_id = search["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["path"] == "کاتب.md")
        .unwrap()["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/stories/{story_id}/memberships"),
            Some(json!({"document_id": document_id, "role": "primary", "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Filtered: only the member, and documents_searched counts the scope.
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&story={story_id}", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["documents_searched"], 1);
    let hits = body["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], "کاتب.md");
    assert_eq!(hits[0]["stories"][0]["label"], "کاتب");
    assert_eq!(hits[0]["stories"][0]["role"], "primary");
    assert_eq!(hits[0]["stories"][0]["via_block"], false);

    // Role filter and annotation in unfiltered search.
    let (_, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&role=frame", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(body["hits"].as_array().unwrap().len(), 0);
    let (_, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}", percent_encode("کتاب")),
            None,
        )
        .await;
    let annotated = body["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["path"] == "کاتب.md")
        .unwrap();
    assert_eq!(annotated["stories"][0]["label"], "کاتب");

    // Unknown story is named; malformed id and unregistered role are invalid.
    let (status, body) = fx
        .call(
            "GET",
            &format!(
                "/api/search?q={}&story=00000000-0000-0000-0000-000000000099",
                percent_encode("کتاب")
            ),
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_story")
    );
    for suffix in ["&story=not-an-id", "&role=hero"] {
        let (status, body) = fx
            .call(
                "GET",
                &format!("/api/search?q={}{suffix}", percent_encode("کتاب")),
                None,
            )
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (StatusCode::BAD_REQUEST, "invalid"),
            "{suffix}"
        );
    }
}

// ---- story-membership candidates (DEC-022) ---------------------------------------------

#[tokio::test]
async fn membership_candidates_can_be_listed_accepted_and_rejected() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-candidates");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("کاتب.md"), "# کاتب\nمتن داستان کاتب\n").unwrap();
    fs::write(
        vault.join("یادداشت.md"),
        "# یادداشت\nبه [[کاتب]] ارجاع می‌دهد\n",
    )
    .unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // Creating the story proposes both notes: the heading/file name match
    // and the wikilink reference. Nothing is a member yet.
    let (status, body) = fx
        .call(
            "POST",
            "/api/stories",
            Some(json!({ "label": "کاتب", "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = fx.call("GET", "/api/membership-candidates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let candidates = body["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2, "{body}");
    let by_path = |path: &str| {
        candidates
            .iter()
            .find(|candidate| candidate["document_path"] == path)
            .unwrap_or_else(|| panic!("no candidate for {path}: {body}"))
    };
    let heading = by_path("کاتب.md");
    assert_eq!(heading["story_label"], "کاتب");
    assert_eq!(heading["review_state"], "unreviewed");
    let kinds: Vec<&str> = heading["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|signal| signal["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"heading_title"), "{kinds:?}");
    assert!(kinds.contains(&"file_name"), "{kinds:?}");
    let linked = by_path("یادداشت.md");
    assert_eq!(linked["signals"][0]["kind"], "wikilink");

    // Unregistered roles and anonymous judgements are refused; unknown
    // candidates are named.
    let heading_id = heading["id"].as_i64().unwrap();
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/membership-candidates/{heading_id}/accept"),
            Some(json!({ "role": "hero" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/membership-candidates/{heading_id}/accept"),
            Some(json!({ "role": "primary", "decided_by": "  " })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            "/api/membership-candidates/999/accept",
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_candidate")
    );

    // Accept with a chosen role: the membership exists, the candidate
    // leaves the pending queue, and judging it again conflicts.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/membership-candidates/{heading_id}/accept"),
            Some(json!({ "role": "frame", "decided_by": "منوچهر", "reason": "خودش است" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["membership"]["role"], "frame");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/membership-candidates/{heading_id}/reject"),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "story_conflict")
    );

    // Reject the other; the pending queue empties and the decided list
    // keeps both judgements.
    let linked_id = linked["id"].as_i64().unwrap();
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/membership-candidates/{linked_id}/reject"),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = fx.call("GET", "/api/membership-candidates", None).await;
    assert_eq!(body["candidates"], json!([]));
    let (_, body) = fx
        .call("GET", "/api/membership-candidates?state=all", None)
        .await;
    let all = body["candidates"].as_array().unwrap();
    assert_eq!(all.len(), 2);
    assert!(all
        .iter()
        .all(|candidate| candidate["judgements"].as_array().unwrap().len() == 1));

    // The story now has exactly the accepted member.
    let (_, body) = fx.call("GET", "/api/stories", None).await;
    let memberships = body["stories"][0]["memberships"].as_array().unwrap();
    assert_eq!(memberships.len(), 1);
    assert_eq!(memberships[0]["role"], "frame");
}

#[tokio::test]
async fn entity_candidates_can_be_extracted_listed_accepted_and_rejected() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-entities");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("note.md"),
        "---\ncharacter: ایرج\n---\nایرج به [[مشهد]] رفت.\n",
    )
    .unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // Extraction is explicit; with no model chosen the deterministic
    // candidates are stored and the report says why no model ran.
    let (status, body) = fx
        .call("POST", "/api/entities/extract", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["extraction"]["model_error"]["code"], "no_model");
    assert_eq!(body["extraction"]["entity_candidates_new"], 2, "{body}");

    let (status, body) = fx.call("GET", "/api/entity-candidates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let candidates = body["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2, "{body}");
    let by_name = |name: &str| {
        candidates
            .iter()
            .find(|candidate| candidate["name"] == name)
            .unwrap_or_else(|| panic!("no candidate {name}: {body}"))
    };
    let iraj = by_name("ایرج");
    assert_eq!(iraj["kind"], "character");
    assert_eq!(iraj["mentions"][0]["evidence_text"], "ایرج");
    assert_eq!(iraj["mentions"][0]["document_path"], "note.md");
    let mashhad = by_name("مشهد");
    assert_eq!(mashhad["kind"], "unknown");
    assert_eq!(mashhad["mentions"][0]["source"], "wikilink");

    // Unregistered kinds, anonymous judgements and unknown candidates
    // are refused with stable codes.
    let mashhad_id = mashhad["id"].as_i64().unwrap();
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entity-candidates/{mashhad_id}/accept"),
            Some(json!({ "kind": "hero" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entity-candidates/{mashhad_id}/accept"),
            Some(json!({ "kind": "place", "decided_by": "  " })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call("POST", "/api/entity-candidates/999/accept", Some(json!({})))
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_entity_candidate")
    );

    // Accept with a chosen kind; re-judging is a conflict. Reject the
    // other; the accepted list shows exactly one entity.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entity-candidates/{mashhad_id}/accept"),
            Some(json!({ "kind": "place", "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["entity"]["label"], "مشهد");
    assert_eq!(body["entity"]["kind"], "place");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entity-candidates/{mashhad_id}/reject"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "entity_conflict")
    );
    let iraj_id = iraj["id"].as_i64().unwrap();
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/entity-candidates/{iraj_id}/reject"),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = fx.call("GET", "/api/entities", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["entities"].as_array().unwrap().len(), 1);
    assert_eq!(body["entities"][0]["label"], "مشهد");
    let (status, body) = fx.call("GET", "/api/entity-candidates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["candidates"].as_array().unwrap().len(), 0);
    // No relation candidates without a model; co-occurrence proposes none.
    let (status, body) = fx.call("GET", "/api/relation-candidates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["candidates"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn motif_candidates_can_be_extracted_listed_accepted_and_rejected() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-motifs");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("a.md"),
        "شب بود و سایهٔ خط‌خطی روی دیوار افتاد. ایرج چراغ را خاموش کرد.\n",
    )
    .unwrap();
    fs::write(
        vault.join("b.md"),
        "صبح، سایهٔ خط‌خطی باز هم آنجا بود، کنار پنجرهٔ اتاق دکتر.\n",
    )
    .unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // The same explicit extraction proposes motif candidates from
    // recurrence, with no model chosen.
    let (status, body) = fx
        .call("POST", "/api/entities/extract", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["extraction"]["motif_candidates_new"].as_u64().unwrap() >= 1,
        "{body}"
    );

    let (status, body) = fx.call("GET", "/api/motif-candidates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let candidates = body["candidates"].as_array().unwrap();
    let shadow = candidates
        .iter()
        .find(|candidate| {
            candidate["label"]
                .as_str()
                .is_some_and(|label| label.contains("سایه"))
        })
        .unwrap_or_else(|| panic!("no motif candidate: {body}"));
    assert_eq!(shadow["document_count"], 2, "{body}");
    assert!(shadow["basis"]["recurrence"].is_object(), "{body}");
    assert_eq!(shadow["occurrences"].as_array().unwrap().len(), 2, "{body}");
    assert_eq!(shadow["occurrences"][0]["source"], "recurrence");
    let shadow_id = shadow["id"].as_i64().unwrap();

    // Empty labels, anonymous judgements and unknown candidates are
    // refused with stable codes.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/motif-candidates/{shadow_id}/accept"),
            Some(json!({ "label": "  ", "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call("POST", "/api/motif-candidates/999/accept", Some(json!({})))
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_motif_candidate")
    );

    // Accept with an edited label; re-judging is a conflict; the
    // accepted list shows the motif with its occurrences.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/motif-candidates/{shadow_id}/accept"),
            Some(json!({ "label": "سایهٔ خط‌خطیِ دیوار", "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["motif"]["label"], "سایهٔ خط‌خطیِ دیوار");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/motif-candidates/{shadow_id}/reject"),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "motif_conflict")
    );
    let (status, body) = fx.call("GET", "/api/motifs", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["motifs"].as_array().unwrap().len(), 1);
    assert_eq!(body["motifs"][0]["label"], "سایهٔ خط‌خطیِ دیوار");
    assert_eq!(body["motifs"][0]["document_count"], 2);
}

// ---- semantic retrieval (DEC-025) -----------------------------------------------------

/// A fake Ollama for embeddings: `/api/tags` lists the model,
/// `/api/embed` answers deterministic keyword vectors.
fn fake_embed_ollama() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 8192];
            let mut body_len = None;
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buffer[..n]);
                        if body_len.is_none() {
                            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                                body_len = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                                    .map(|len| end + 4 + len);
                            }
                        }
                        if body_len.is_some_and(|total| request.len() >= total) {
                            break;
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let body = if text.starts_with("POST /api/embed") {
                let json_start = text.find("\r\n\r\n").map(|at| at + 4).unwrap_or(text.len());
                let value: Value = serde_json::from_str(&text[json_start..]).unwrap_or_default();
                let embeddings: Vec<Vec<f64>> = value["input"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(|input| {
                        let input = input.as_str().unwrap_or("");
                        if input.contains("سایه") {
                            vec![1.0, 0.0, 0.0]
                        } else if input.contains("کتاب") {
                            vec![0.0, 1.0, 0.0]
                        } else {
                            vec![0.0, 0.0, 1.0]
                        }
                    })
                    .collect();
                json!({ "embeddings": embeddings }).to_string()
            } else {
                json!({ "models": [{ "name": "fake-embed", "size": 1000 }] }).to_string()
            };
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.flush();
        }
    });
    address
}

#[tokio::test]
async fn semantic_search_index_and_status_endpoints() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-semantic");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("سایه.md"),
        "# سایه\nسایهٔ خط‌خطی روی دیوار افتاد.\n",
    )
    .unwrap();
    fs::write(vault.join("کتاب.md"), "# کتاب\nاو کتاب را خواند.\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // An unregistered mode is refused, never guessed.
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&mode=magic", percent_encode("سایه")),
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    assert_eq!(body["error"]["field"], "mode");

    // No embedding model yet: status is clear, semantic answers empty
    // with the status, hybrid answers lexically and says why.
    let (status, body) = fx.call("GET", "/api/search/index", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["semantic_index"]["model"], Value::Null);
    assert_eq!(body["semantic_index"]["indexed_chunks"], 0);
    assert!(body["semantic_index"]["missing_chunks"].as_u64().unwrap() > 0);
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&mode=semantic", percent_encode("سایه")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "semantic");
    assert_eq!(body["hits"].as_array().unwrap().len(), 0);
    assert_eq!(body["model_error"]["code"], "no_model");
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&mode=hybrid", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"][0]["path"], "کتاب.md");
    assert_eq!(body["model_error"]["code"], "no_model");

    // Choose the embedding model (separate from the generation model)
    // and build the index explicitly.
    let address = fake_embed_ollama();
    fx.call(
        "PUT",
        "/api/settings/ollama-address",
        Some(json!({"address": address})),
    )
    .await;
    let (status, body) = fx
        .call(
            "PUT",
            "/api/settings/ollama-embedding-model",
            Some(json!({"model": "fake-embed"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"]["ollama"]["embedding_model"], "fake-embed");
    assert_eq!(body["settings"]["ollama"]["model"], Value::Null);
    let (status, body) = fx.call("POST", "/api/search/index", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["semantic_indexing"]["chunks_indexed"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(body["semantic_indexing"]["dimension"], 3);
    assert_eq!(body["semantic_indexing"]["model_error"], Value::Null);

    let (_, body) = fx.call("GET", "/api/search/index", None).await;
    assert_eq!(body["semantic_index"]["model"], "fake-embed");
    assert!(body["semantic_index"]["indexed_chunks"].as_u64().unwrap() > 0);
    assert_eq!(body["semantic_index"]["missing_chunks"], 0);
    assert_eq!(body["semantic_index"]["stale_chunks"], 0);

    // Semantic search finds the shadow note with its cosine and the
    // exact fragment; hybrid keeps both score parts.
    let (status, body) = fx
        .call(
            "GET",
            &format!(
                "/api/search?q={}&mode=semantic",
                percent_encode("سایه‌ای تاریک")
            ),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"][0]["path"], "سایه.md");
    assert!((body["hits"][0]["semantic_score"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    assert!(body["hits"][0]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["fragment"] == "سایهٔ خط‌خطی روی دیوار افتاد."));
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}&mode=hybrid", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"][0]["path"], "کتاب.md");
    assert!(body["hits"][0]["lexical_score"].as_f64().unwrap() > 0.0);
    assert!(body["hits"][0]["semantic_score"].as_f64().unwrap() > 0.0);

    // Lexical search is unchanged and carries no semantic score.
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={}", percent_encode("کتاب")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "lexical");
    assert_eq!(body["hits"][0]["semantic_score"], Value::Null);
}

// ---- scan preview (DEC-026) -----------------------------------------------------------

#[tokio::test]
async fn scan_preview_classifies_without_saving_and_the_job_then_matches() {
    let fx = Fx::new();
    // No vault chosen yet.
    let (status, body) = fx.call("POST", "/api/scan/preview", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error_code(&body), "no_vault");

    let vault = fx.base.join("vault-preview");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("ثابت.md"), "# ثابت\n\nهمان متن.\n").unwrap();
    fs::write(vault.join("تغییر.md"), "# تغییر\n\nمتن نخست.\n").unwrap();
    fs::write(vault.join("حذف.md"), "# حذف\n\nمتن حذف.\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;

    // Before any ingest everything is new, and previewing saves nothing:
    // a second preview says exactly the same.
    for _ in 0..2 {
        let (status, body) = fx.call("POST", "/api/scan/preview", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let preview = &body["preview"];
        assert_eq!(preview["files_seen"], 3);
        assert_eq!(preview["created"], 3);
        assert_eq!(preview["unchanged"], 0);
        assert_eq!(preview["items"].as_array().unwrap().len(), 3);
        assert_eq!(preview["items"][0]["kind"], "new");
        assert_eq!(preview["truncated"], 0);
    }

    fx.call("POST", "/api/job/start", None).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, state) = fx.call("GET", "/api/state", None).await;
        if state["job"]["state"] == "idle" {
            assert_eq!(state["job"]["last_outcome"]["report"]["created"], 3);
            break;
        }
        assert!(Instant::now() < deadline, "the job did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    fs::write(vault.join("تازه.md"), "# تازه\n\nمتن تازه.\n").unwrap();
    fs::write(vault.join("تغییر.md"), "# تغییر\n\nمتن دوم، با افزوده.\n").unwrap();
    fs::remove_file(vault.join("حذف.md")).unwrap();

    let (status, body) = fx.call("POST", "/api/scan/preview", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview = body["preview"].clone();
    assert_eq!(preview["files_seen"], 3);
    assert_eq!(preview["created"], 1);
    assert_eq!(preview["changed"], 1);
    assert_eq!(preview["unchanged"], 1);
    assert_eq!(preview["absent"], 1);
    assert_eq!(preview["unreadable"], 0);
    let kinds: Vec<(&str, &str)> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["path"].as_str().unwrap(),
                item["kind"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(kinds.contains(&("تازه.md", "new")), "{kinds:?}");
    assert!(kinds.contains(&("تغییر.md", "changed")), "{kinds:?}");
    assert!(kinds.contains(&("حذف.md", "absent")), "{kinds:?}");
    assert!(kinds.contains(&("ثابت.md", "unchanged")), "{kinds:?}");

    // The job that follows does what the preview said.
    fx.call("POST", "/api/job/start", None).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, state) = fx.call("GET", "/api/state", None).await;
        if state["job"]["state"] == "idle" {
            let report = &state["job"]["last_outcome"]["report"];
            assert_eq!(report["files_seen"], preview["files_seen"]);
            assert_eq!(report["created"], preview["created"]);
            assert_eq!(report["new_revisions"], preview["changed"]);
            assert_eq!(report["tombstones"], preview["absent"]);
            break;
        }
        assert!(Instant::now() < deadline, "the job did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The folder disappears: a stable code, so the page can ask the
    // moved-vault question.
    fs::rename(&vault, fx.base.join("vault-preview-gone")).unwrap();
    let (status, body) = fx.call("POST", "/api/scan/preview", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), "vault_missing");
}

#[tokio::test]
async fn search_filters_by_accepted_entity_and_motif() {
    // DEC-027: entity=/motif= restrict search to documents with that
    // evidence in the active revision; hits carry the annotation;
    // unknown ids are named 404s, malformed ids 400 invalid.
    let fx = Fx::new();
    let vault = fx.base.join("vault-search-filters");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("a.md"),
        "---\ncharacter: ایرج\nmotif: سایهٔ خط‌خطی\n---\nکتاب روی میز بود و سایهٔ خط‌خطی روی دیوار افتاد.\n",
    )
    .unwrap();
    fs::write(vault.join("b.md"), "کتاب دیگری هم اینجاست.\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    fx.call("POST", "/api/entities/extract", Some(json!({})))
        .await;

    let (_, body) = fx.call("GET", "/api/entity-candidates", None).await;
    let iraj = body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["name"] == "ایرج")
        .unwrap()
        .clone();
    let (status, body) = fx
        .call(
            "POST",
            &format!(
                "/api/entity-candidates/{}/accept",
                iraj["id"].as_i64().unwrap()
            ),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entity_id = body["entity"]["id"].as_str().unwrap().to_string();

    let (_, body) = fx.call("GET", "/api/motif-candidates", None).await;
    let shadow = body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| {
            candidate["label"]
                .as_str()
                .is_some_and(|label| label.contains("سایه"))
        })
        .unwrap()
        .clone();
    let (status, body) = fx
        .call(
            "POST",
            &format!(
                "/api/motif-candidates/{}/accept",
                shadow["id"].as_i64().unwrap()
            ),
            Some(json!({ "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let motif_id = body["motif"]["id"].as_str().unwrap().to_string();

    let query = percent_encode("کتاب");
    for path in [
        format!("/api/search?q={query}&entity={entity_id}"),
        format!("/api/search?q={query}&motif={motif_id}"),
        format!("/api/search?q={query}&entity={entity_id}&motif={motif_id}"),
    ] {
        let (status, body) = fx.call("GET", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["documents_searched"], 1, "{body}");
        let hits = body["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "{body}");
        assert_eq!(hits[0]["path"], "a.md");
        assert_eq!(hits[0]["entities"][0]["label"], "ایرج");
        assert_eq!(hits[0]["entities"][0]["kind"], "character");
        assert!(hits[0]["motifs"][0]["label"]
            .as_str()
            .is_some_and(|label| label.contains("سایه")));
    }

    // Unknown and malformed ids are refused, never silent empties.
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&entity=00000000-0000-0000-0000-000000000099"),
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_entity")
    );
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&motif=00000000-0000-0000-0000-000000000099"),
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_motif")
    );
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={query}&entity=iraj"), None)
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    assert_eq!(body["error"]["field"], "entity");
}

// ---- story merge/split UI API (DEC-028) ------------------------------------------------

#[tokio::test]
async fn stories_merge_unmerge_split_and_membership_edits_by_judgement() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-merge");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("a.md"), "# کاتب\nمتن سایه\n").unwrap();
    fs::write(vault.join("b.md"), "# قاب\nمتن سایه\n").unwrap();
    fs::write(vault.join("c.md"), "# سوم\nمتن سایه\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    // The document picker lists live documents with paths.
    let (status, body) = fx.call("GET", "/api/documents", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let documents = body["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 3);
    assert_eq!(body["truncated"], false);
    let doc = |path: &str| {
        documents.iter().find(|d| d["path"] == path).unwrap()["document_id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let make_story = |label: &'static str| {
        let fx = &fx;
        async move {
            let (status, body) = fx
                .call(
                    "POST",
                    "/api/stories",
                    Some(json!({"label": label, "decided_by": "منوچهر"})),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["story"]["id"].as_str().unwrap().to_string()
        }
    };
    let first = make_story("کاتب").await;
    let second = make_story("قاب").await;
    let add = |story: String, document: String, role: &'static str| {
        let fx = &fx;
        async move {
            let (status, body) = fx
                .call(
                    "POST",
                    &format!("/api/stories/{story}/memberships"),
                    Some(json!({"document_id": document, "role": role, "decided_by": "منوچهر"})),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["membership"]["id"].as_str().unwrap().to_string()
        }
    };
    let member_a = add(first.clone(), doc("a.md"), "primary").await;
    let member_c = add(first.clone(), doc("c.md"), "parallel").await;
    add(second.clone(), doc("b.md"), "frame").await;

    // Anonymous judgement is refused; a named merge links the stories.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/merge"),
            Some(json!({"other_story_id": second, "decided_by": "  "})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/merge"),
            Some(
                json!({"other_story_id": second, "decided_by": "منوچهر", "reason": "یک روایت است"}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let link_id = body["link"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["link"]["kind"], "merge");

    // Merged filter covers both stories' members (DEC-021 transitivity).
    let query = percent_encode("سایه");
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={query}&story={first}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"].as_array().unwrap().len(), 3, "{body}");

    // Detail shows members with paths, the merge link and judgement history.
    let (status, body) = fx.call("GET", &format!("/api/stories/{first}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let detail = &body["story"];
    assert_eq!(detail["memberships"].as_array().unwrap().len(), 2);
    assert_eq!(detail["memberships"][0]["document_path"], "a.md");
    assert_eq!(detail["links"][0]["other_label"], "قاب");
    assert_eq!(detail["links"][0]["superseded"], false);
    let kinds: Vec<&str> = detail["judgements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"merge"), "{kinds:?}");
    let (status, body) = fx
        .call(
            "GET",
            "/api/stories/00000000-0000-0000-0000-000000000099",
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_story")
    );

    // Role change and removal supersede; history keeps the rows.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/memberships/{member_c}/role"),
            Some(json!({"role": "excerpt", "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["membership"]["role"], "excerpt");
    let moved_member = body["membership"]["id"].as_str().unwrap().to_string();
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/memberships/{member_a}/remove"),
            Some(json!({"decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/memberships/{member_a}/remove"),
            Some(json!({"decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "story_conflict")
    );

    // Split the remaining member onto a fresh story; unmerge the link.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{second}/split"),
            Some(json!({"label": "جدا", "membership_ids": [], "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "story_conflict")
    );
    let (_, detail) = fx
        .call("GET", &format!("/api/stories/{second}"), None)
        .await;
    let member_b = detail["story"]["memberships"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Splitting away the only member is refused (primary branch keeps one).
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{second}/split"),
            Some(json!({"label": "جدا", "membership_ids": [member_b], "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "story_conflict")
    );
    // Give the first story a second current member again, then split it out.
    add(first.clone(), doc("a.md"), "primary").await;
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/split"),
            Some(
                json!({"label": "شاخه", "membership_ids": [moved_member], "decided_by": "منوچهر"}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["story"]["label"], "شاخه");
    assert_eq!(body["link"]["kind"], "split");
    let branch_id = body["story"]["id"].as_str().unwrap().to_string();
    let (_, detail) = fx
        .call("GET", &format!("/api/stories/{branch_id}"), None)
        .await;
    assert_eq!(detail["story"]["memberships"].as_array().unwrap().len(), 1);
    assert_eq!(detail["story"]["memberships"][0]["document_path"], "c.md");

    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/stories/{first}/unmerge"),
            Some(json!({"link_id": link_id, "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = fx.call("GET", &format!("/api/stories/{first}"), None).await;
    let merge_link = detail["story"]["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["kind"] == "merge")
        .unwrap();
    assert_eq!(merge_link["superseded"], true);
    let kinds: Vec<&str> = detail["story"]["judgements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["kind"].as_str().unwrap())
        .collect();
    for kind in [
        "merge",
        "unmerge",
        "split",
        "remove_membership",
        "change_membership_role",
    ] {
        assert!(kinds.contains(&kind), "{kind} missing from {kinds:?}");
    }
}

// ---- entity and motif merge/split API (DEC-029) ----------------------------------------

#[tokio::test]
async fn entities_and_motifs_merge_unmerge_split_by_judgement() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-merge-split");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("a.md"),
        "---\ncharacter: ایرج\nmotif: سایهٔ خط‌خطی\n---\nکتاب و [[ایرج]] اینجاست.\n",
    )
    .unwrap();
    fs::write(
        vault.join("b.md"),
        "---\ncharacter: آقای ایرج\nmotif: قاب خالی\n---\nکتاب دیگری\n",
    )
    .unwrap();
    fs::write(vault.join("c.md"), "کتاب بی‌ربط\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    fx.call("POST", "/api/entities/extract", Some(json!({})))
        .await;

    let accept_entity = |name: &'static str| {
        let fx = &fx;
        async move {
            let (_, body) = fx.call("GET", "/api/entity-candidates", None).await;
            let candidate = body["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|candidate| candidate["name"] == name)
                .unwrap_or_else(|| panic!("{name} proposed: {body}"))
                .clone();
            let (status, body) = fx
                .call(
                    "POST",
                    &format!(
                        "/api/entity-candidates/{}/accept",
                        candidate["id"].as_i64().unwrap()
                    ),
                    Some(json!({ "decided_by": "منوچهر" })),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["entity"]["id"].as_str().unwrap().to_string()
        }
    };
    let iraj = accept_entity("ایرج").await;
    let agha = accept_entity("آقای ایرج").await;
    let accept_motif = |part: &'static str| {
        let fx = &fx;
        async move {
            let (_, body) = fx.call("GET", "/api/motif-candidates", None).await;
            let candidate = body["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|candidate| {
                    candidate["label"]
                        .as_str()
                        .is_some_and(|label| label.contains(part))
                })
                .unwrap_or_else(|| panic!("motif {part} proposed: {body}"))
                .clone();
            let (status, body) = fx
                .call(
                    "POST",
                    &format!(
                        "/api/motif-candidates/{}/accept",
                        candidate["id"].as_i64().unwrap()
                    ),
                    Some(json!({ "decided_by": "منوچهر" })),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["motif"]["id"].as_str().unwrap().to_string()
        }
    };
    let shadow = accept_motif("سایه").await;
    let frame = accept_motif("قاب").await;

    // Anonymous judgement is refused; a named merge links the entities.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/merge"),
            Some(json!({ "other_entity_id": agha, "decided_by": "  " })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/merge"),
            Some(json!({
                "other_entity_id": agha,
                "decided_by": "منوچهر",
                "reason": "یک نفر است"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entity_link = body["link"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["link"]["kind"], "merge");

    // The merged filter covers both entities' documents; the accepted
    // list names the merge partners.
    let query = percent_encode("کتاب");
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={query}&entity={iraj}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"].as_array().unwrap().len(), 2, "{body}");
    let (_, body) = fx.call("GET", "/api/entities", None).await;
    let listed = body["entities"].as_array().unwrap();
    let iraj_row = listed.iter().find(|row| row["id"] == iraj).unwrap();
    assert_eq!(iraj_row["merged_with"], json!([agha]));

    // Detail shows mentions with ids, the merge link and history.
    let (status, body) = fx.call("GET", &format!("/api/entities/{iraj}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let detail = &body["entity"];
    assert_eq!(detail["label"], "ایرج");
    assert_eq!(detail["mentions"].as_array().unwrap().len(), 2, "{body}");
    assert!(detail["mentions"][0]["id"].as_i64().is_some());
    assert_eq!(detail["links"][0]["other_label"], "آقای ایرج");
    assert_eq!(detail["links"][0]["superseded"], false);
    assert_eq!(detail["judgements"][0]["kind"], "merge");
    assert_eq!(detail["judgements"][0]["decided_by"], "منوچهر");
    let (status, body) = fx
        .call(
            "GET",
            "/api/entities/00000000-0000-0000-0000-000000000099",
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_entity")
    );

    // Split-all and split-none are conflicts; splitting one mention
    // onto a fresh entity works and the histories record it.
    let mention_ids: Vec<i64> = detail["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mention| mention["id"].as_i64().unwrap())
        .collect();
    for moved in [json!([]), json!(mention_ids)] {
        let (status, body) = fx
            .call(
                "POST",
                &format!("/api/entities/{iraj}/split"),
                Some(json!({
                    "label": "ایرجِ جوان",
                    "kind": "character",
                    "mention_ids": moved,
                    "decided_by": "منوچهر"
                })),
            )
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (StatusCode::CONFLICT, "entity_conflict"),
            "{body}"
        );
    }
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/split"),
            Some(json!({
                "label": "ایرجِ جوان",
                "kind": "character",
                "mention_ids": [mention_ids[0]],
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["entity"]["label"], "ایرجِ جوان");
    assert_eq!(body["link"]["kind"], "split");
    let branch = body["entity"]["id"].as_str().unwrap().to_string();
    let (_, body) = fx
        .call("GET", &format!("/api/entities/{branch}"), None)
        .await;
    assert_eq!(body["entity"]["mentions"].as_array().unwrap().len(), 1);
    assert_eq!(body["entity"]["judgements"][0]["kind"], "split");
    // An unknown mention is a named 404.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/split"),
            Some(json!({
                "label": "دیگری",
                "kind": "character",
                "mention_ids": [9999],
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_mention")
    );

    // Unmerge narrows the filter again; twice is a conflict, and an
    // unknown link is a named 404.
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/unmerge"),
            Some(json!({ "link_id": entity_link, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = fx
        .call("GET", &format!("/api/search?q={query}&entity={iraj}"), None)
        .await;
    assert_eq!(body["hits"].as_array().unwrap().len(), 1, "{body}");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/unmerge"),
            Some(json!({ "link_id": entity_link, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "entity_conflict")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/entities/{iraj}/unmerge"),
            Some(json!({
                "link_id": "00000000-0000-0000-0000-000000000099",
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_entity_link")
    );

    // Motifs merge, filter together, split and unmerge the same way.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/motifs/{shadow}/merge"),
            Some(json!({ "other_motif_id": frame, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let motif_link = body["link"]["id"].as_str().unwrap().to_string();
    let (_, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&motif={shadow}"),
            None,
        )
        .await;
    assert_eq!(body["hits"].as_array().unwrap().len(), 2, "{body}");
    let (_, body) = fx.call("GET", "/api/motifs", None).await;
    let shadow_row = body["motifs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == shadow)
        .unwrap();
    assert_eq!(shadow_row["merged_with"], json!([frame]));
    let (status, body) = fx.call("GET", &format!("/api/motifs/{shadow}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["motif"]["occurrences"].as_array().unwrap().len(), 1);
    assert_eq!(body["motif"]["links"][0]["other_label"], "قاب خالی");
    // Splitting the only occurrence away is refused.
    let occurrence_id = body["motif"]["occurrences"][0]["id"].as_i64().unwrap();
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/motifs/{shadow}/split"),
            Some(json!({
                "label": "سایهٔ دیگر",
                "occurrence_ids": [occurrence_id],
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "motif_conflict")
    );
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/motifs/{shadow}/unmerge"),
            Some(json!({ "link_id": motif_link, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&motif={shadow}"),
            None,
        )
        .await;
    assert_eq!(body["hits"].as_array().unwrap().len(), 1, "{body}");
    let (status, body) = fx
        .call(
            "GET",
            "/api/motifs/00000000-0000-0000-0000-000000000099",
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_motif")
    );
}

// ---- block-membership picker API (DEC-030) ----------------------------------------------

#[tokio::test]
async fn document_blocks_are_listed_and_a_block_joins_a_story_by_judgement() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-blocks");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("a.md"),
        "# کاتب\n\nایرج سایه را دید.\n\n## بخش دوم\n\nپزشک کتاب را بست.\n",
    )
    .unwrap();
    fs::write(vault.join("b.md"), "# قاب\nمتن سایه\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({"path": vault.to_str().unwrap()})),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));

    let (_, body) = fx.call("GET", "/api/documents", None).await;
    let document = body["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["path"] == "a.md")
        .unwrap()["document_id"]
        .as_str()
        .unwrap()
        .to_string();

    // The block list: top-level blocks, kind, heading context, preview.
    let (status, body) = fx
        .call("GET", &format!("/api/documents/{document}/blocks"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["truncated"], false);
    let blocks = body["blocks"].as_array().unwrap();
    let kinds: Vec<&str> = blocks.iter().map(|b| b["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["heading", "paragraph", "heading", "paragraph"]);
    assert_eq!(blocks[1]["preview"], "ایرج سایه را دید.");
    assert_eq!(blocks[1]["heading"], "کاتب");
    assert_eq!(blocks[1]["preview_truncated"], false);
    assert_eq!(blocks[3]["heading"], "بخش دوم");
    let block_id = blocks[1]["block_id"].as_i64().unwrap();

    // Unknown and malformed documents are refused, never silent empties.
    let (status, body) = fx
        .call(
            "GET",
            "/api/documents/00000000-0000-0000-0000-000000000099/blocks",
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_document")
    );
    let (status, body) = fx.call("GET", "/api/documents/iraj/blocks", None).await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    assert_eq!(body["error"]["field"], "document_id");

    let (_, body) = fx
        .call(
            "POST",
            "/api/stories",
            Some(json!({"label": "کاتب", "decided_by": "منوچهر"})),
        )
        .await;
    let story = body["story"]["id"].as_str().unwrap().to_string();

    // Anonymous judgement is refused; a named one adds the block.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{story}/memberships"),
            Some(json!({"block_id": block_id, "role": "primary", "decided_by": "  "})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{story}/memberships"),
            Some(json!({"block_id": block_id, "role": "primary", "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["membership"]["block_id"], block_id);
    let member = body["membership"]["id"].as_str().unwrap().to_string();

    // The same block again is a conflict, not a second membership.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/stories/{story}/memberships"),
            Some(json!({"block_id": block_id, "role": "frame", "decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "story_conflict")
    );

    // Story-filtered search includes the document, in-block match marked.
    let query = percent_encode("سایه");
    let (status, body) = fx
        .call("GET", &format!("/api/search?q={query}&story={story}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{body}");
    assert_eq!(hits[0]["path"], "a.md");
    assert!(
        hits[0]["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["in_member_block"] == true),
        "{body}"
    );

    // Removal supersedes; detail history shows add and remove judgements.
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/stories/{story}/memberships/{member}/remove"),
            Some(json!({"decided_by": "منوچهر"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = fx.call("GET", &format!("/api/stories/{story}"), None).await;
    let detail = &body["story"];
    assert_eq!(detail["memberships"][0]["block_id"], block_id);
    assert_eq!(detail["memberships"][0]["superseded"], true);
    let kinds: Vec<&str> = detail["judgements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"add_membership"), "{kinds:?}");
    assert!(kinds.contains(&"remove_membership"), "{kinds:?}");
}

#[tokio::test]
async fn search_filters_by_source_date_and_review_state() {
    // DEC-031: source=/modified_from=/modified_to=/review= restrict
    // search and compose; /api/search/filters lists the dropdown
    // values; unknown source/relation type are named 404s, malformed
    // instants, inverted ranges and unregistered review values are
    // 400 invalid naming the field. Hits carry pending_review.
    let fx = Fx::new();
    let vault = fx.base.join("vault-search-source");
    fs::create_dir_all(vault.join("Stories")).unwrap();
    fs::write(
        vault.join("Stories/a.md"),
        "کتاب کهنه و [[مشهد]] در آن بود.\n",
    )
    .unwrap();
    fs::write(vault.join("b.md"), "کتاب تازه روی قفسه ماند.\n").unwrap();
    let old_ms = 1_700_000_000_000i64;
    fs::File::options()
        .write(true)
        .open(vault.join("Stories/a.md"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(old_ms as u64))
        .unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    fx.call("POST", "/api/entities/extract", Some(json!({})))
        .await;

    let (status, body) = fx.call("GET", "/api/search/filters", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["sources"], json!([".", "Stories"]));
    assert_eq!(body["relation_types"], json!([]));

    let paths = |body: &Value| {
        let mut paths: Vec<String> = body["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["path"].as_str().unwrap().to_string())
            .collect();
        paths.sort();
        paths
    };
    let q = "/api/search?q=%DA%A9%D8%AA%D8%A7%D8%A8"; // کتاب
    let (status, body) = fx.call("GET", &format!("{q}&source=Stories"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(paths(&body), vec!["Stories/a.md".to_string()]);
    assert_eq!(body["hits"][0]["pending_review"], true);
    assert_eq!(body["hits"][0]["relations"], json!([]));
    let (_, body) = fx.call("GET", &format!("{q}&source=."), None).await;
    assert_eq!(paths(&body), vec!["b.md".to_string()]);
    let (_, body) = fx
        .call(
            "GET",
            &format!(
                "{q}&modified_from={}&modified_to={}",
                old_ms - 1,
                old_ms + 1
            ),
            None,
        )
        .await;
    assert_eq!(paths(&body), vec!["Stories/a.md".to_string()]);
    let (_, body) = fx.call("GET", &format!("{q}&review=pending"), None).await;
    assert_eq!(paths(&body), vec!["Stories/a.md".to_string()]);
    let (_, body) = fx.call("GET", &format!("{q}&review=none"), None).await;
    assert_eq!(paths(&body), vec!["b.md".to_string()]);
    assert_eq!(body["hits"][0]["pending_review"], false);

    for (uri, status_want, code, field) in [
        (
            format!("{q}&source=Nowhere"),
            StatusCode::NOT_FOUND,
            "unknown_source",
            None,
        ),
        (
            format!("{q}&relation=knows"),
            StatusCode::NOT_FOUND,
            "unknown_relation_type",
            None,
        ),
        (
            format!("{q}&review=maybe"),
            StatusCode::BAD_REQUEST,
            "invalid",
            Some("review"),
        ),
        (
            format!("{q}&modified_from=soon"),
            StatusCode::BAD_REQUEST,
            "invalid",
            Some("modified_from"),
        ),
        (
            format!(
                "{q}&modified_from={}&modified_to={}",
                old_ms + 1,
                old_ms - 1
            ),
            StatusCode::BAD_REQUEST,
            "invalid",
            Some("modified_from"),
        ),
    ] {
        let (status, body) = fx.call("GET", &uri, None).await;
        assert_eq!(status, status_want, "{uri}: {body}");
        assert_eq!(body["error"]["code"], code, "{uri}: {body}");
        if let Some(field) = field {
            assert_eq!(body["error"]["field"], field, "{uri}: {body}");
        }
    }
}

// ---- relation merge/split API (DEC-032) ------------------------------------------------

#[tokio::test]
async fn relations_merge_unmerge_split_by_judgement() {
    let fx = Fx::new();
    let vault = fx.base.join("vault-relation-merge");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("a.md"), "کتاب ایرج در تهران زندگی می‌کرد.\n").unwrap();
    fs::write(vault.join("a2.md"), "کتاب ایرج در تهران زندگی می‌کرد و می‌خندید.\n").unwrap();
    fs::write(vault.join("b.md"), "کتاب آقای ایرج در تهران ساکن بود.\n").unwrap();
    fx.call(
        "PUT",
        "/api/vault",
        Some(json!({ "path": vault.to_str().unwrap() })),
    )
    .await;
    fx.call("POST", "/api/job/start", None).await;
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    let inner = r#"{"entities":[],"relations":[
        {"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"},
        {"subject":"آقای ایرج","predicate":"ساکن است در","object":"تهران","evidence":"آقای ایرج در تهران ساکن بود"}
    ]}"#;
    let body: &'static str = Box::leak(
        format!(
            "{{\"response\":{},\"done\":true}}",
            serde_json::to_string(inner).unwrap()
        )
        .into_boxed_str(),
    );
    let address = fake_ollama(body);
    fx.ws.change_ollama_address(Some(address)).unwrap();
    fx.ws
        .change_ollama_model(Some("fake-model".to_string()))
        .unwrap();
    fx.call("POST", "/api/entities/extract", Some(json!({})))
        .await;

    let accept_relation = |subject: &'static str| {
        let fx = &fx;
        async move {
            let (_, body) = fx.call("GET", "/api/relation-candidates", None).await;
            let candidate = body["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|candidate| candidate["subject"] == subject)
                .unwrap_or_else(|| panic!("{subject} proposed: {body}"))
                .clone();
            let (status, body) = fx
                .call(
                    "POST",
                    &format!(
                        "/api/relation-candidates/{}/accept",
                        candidate["id"].as_i64().unwrap()
                    ),
                    Some(json!({ "decided_by": "منوچهر" })),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["relation"]["id"].as_str().unwrap().to_string()
        }
    };
    let lives = accept_relation("ایرج").await;
    let resident = accept_relation("آقای ایرج").await;

    // Anonymous judgement is refused; a named merge links the relations.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/merge"),
            Some(json!({ "other_relation_id": resident, "decided_by": "  " })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::BAD_REQUEST, "invalid")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/merge"),
            Some(json!({
                "other_relation_id": resident,
                "decided_by": "منوچهر",
                "reason": "یک واقعیت است"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let link = body["link"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["link"]["kind"], "merge");
    // Merging the same pair again is a conflict; an unknown relation
    // is a named 404.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{resident}/merge"),
            Some(json!({ "other_relation_id": lives, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "relation_conflict")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/merge"),
            Some(json!({
                "other_relation_id": "00000000-0000-0000-0000-000000000099",
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_relation")
    );

    // The relation-type filter covers the merged group, the accepted
    // list names the partners, and the filter values group the
    // predicates.
    let query = percent_encode("کتاب");
    let predicate = percent_encode("زندگی می‌کند در");
    let (status, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&relation={predicate}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hits"].as_array().unwrap().len(), 3, "{body}");
    let (_, body) = fx.call("GET", "/api/relations", None).await;
    let lives_row = body["relations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == lives)
        .unwrap()
        .clone();
    assert_eq!(lives_row["merged_with"], json!([resident]));
    let (_, body) = fx.call("GET", "/api/search/filters", None).await;
    let group = body["relation_type_groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["predicate"] == "زندگی می‌کند در")
        .unwrap()
        .clone();
    assert_eq!(group["merged_with"], json!(["ساکن است در"]));

    // Detail shows evidence with ids, the merge link and history.
    let (status, body) = fx.call("GET", &format!("/api/relations/{lives}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let detail = &body["relation"];
    assert_eq!(detail["subject"], "ایرج");
    assert_eq!(detail["evidence"].as_array().unwrap().len(), 2, "{body}");
    assert!(detail["evidence"][0]["id"].as_i64().is_some());
    assert_eq!(detail["links"][0]["other_subject"], "آقای ایرج");
    assert_eq!(detail["links"][0]["other_predicate"], "ساکن است در");
    assert_eq!(detail["judgements"][0]["kind"], "merge");
    assert_eq!(detail["judgements"][0]["decided_by"], "منوچهر");
    let (status, body) = fx
        .call(
            "GET",
            "/api/relations/00000000-0000-0000-0000-000000000099",
            None,
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_relation")
    );

    // Split-none and split-all are conflicts; splitting one fragment
    // onto a fresh relation works.
    let evidence_ids: Vec<i64> = detail["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|evidence| evidence["id"].as_i64().unwrap())
        .collect();
    for moved in [json!([]), json!(evidence_ids)] {
        let (status, body) = fx
            .call(
                "POST",
                &format!("/api/relations/{lives}/split"),
                Some(json!({
                    "subject": "ایرجِ جوان",
                    "predicate": "زندگی می‌کند در",
                    "object": "تهران",
                    "evidence_ids": moved,
                    "decided_by": "منوچهر"
                })),
            )
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (StatusCode::CONFLICT, "relation_conflict"),
            "{body}"
        );
    }
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/split"),
            Some(json!({
                "subject": "ایرجِ جوان",
                "predicate": "زندگی می‌کند در",
                "object": "تهران",
                "evidence_ids": [evidence_ids[0]],
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["relation"]["subject"], "ایرجِ جوان");
    assert_eq!(body["link"]["kind"], "split");
    let branch = body["relation"]["id"].as_str().unwrap().to_string();
    let (_, body) = fx
        .call("GET", &format!("/api/relations/{branch}"), None)
        .await;
    assert_eq!(body["relation"]["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(body["relation"]["judgements"][0]["kind"], "split");
    // An unknown evidence row is a named 404.
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/split"),
            Some(json!({
                "subject": "دیگری",
                "predicate": "زندگی می‌کند در",
                "object": "تهران",
                "evidence_ids": [9999],
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_relation_evidence")
    );

    // Unmerge narrows the filter again; twice is a conflict, and an
    // unknown link is a named 404.
    let (status, _) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/unmerge"),
            Some(json!({ "link_id": link, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = fx
        .call(
            "GET",
            &format!("/api/search?q={query}&relation={predicate}"),
            None,
        )
        .await;
    assert_eq!(body["hits"].as_array().unwrap().len(), 2, "{body}");
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/unmerge"),
            Some(json!({ "link_id": link, "decided_by": "منوچهر" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::CONFLICT, "relation_conflict")
    );
    let (status, body) = fx
        .call(
            "POST",
            &format!("/api/relations/{lives}/unmerge"),
            Some(json!({
                "link_id": "00000000-0000-0000-0000-000000000099",
                "decided_by": "منوچهر"
            })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (StatusCode::NOT_FOUND, "unknown_relation_link")
    );
}

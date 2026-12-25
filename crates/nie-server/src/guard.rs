use axum::extract::{Request, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::AppState;

/// The only names a page may use to reach this server. A web page on another site that
/// resolves its own name to 127.0.0.1 (DNS rebinding) arrives with its own name in `Host` and is
/// refused here.
fn host_allowed(host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .contains(&host)
}

fn origin_allowed(origin: &str, port: u16) -> bool {
    let origin = origin.to_ascii_lowercase();
    origin
        .strip_prefix("http://")
        .is_some_and(|host| host_allowed(host, port))
}

/// Refuse requests that are not from the page itself: wrong `Host`, and for anything that can
/// change state, a foreign `Origin` or a cross-site `Sec-Fetch-Site`. The API sends no CORS
/// headers, so a browser never lets another site read an answer either.
pub async fn guard(State(app): State<AppState>, request: Request, next: Next) -> Response {
    let port = app.runtime_port();
    let headers = request.headers();
    let host = headers.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !host_allowed(host, port) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "bad_host",
            "this server only answers requests addressed to its own local address",
        )
        .into_response();
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        let foreign_origin = headers
            .get(ORIGIN)
            .map(|v| !v.to_str().map(|o| origin_allowed(o, port)).unwrap_or(false))
            .unwrap_or(false);
        let foreign_site = headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|site| site == "cross-site" || site == "same-site");
        if foreign_origin || foreign_site {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "bad_origin",
                "this request did not come from the NIE page",
            )
            .into_response();
        }
    }
    next.run(request).await
}

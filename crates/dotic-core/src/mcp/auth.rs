//! Request gate for the MCP endpoint: DNS-rebinding protection (exact
//! `Host`/`Origin` match on the bound port) and bearer-token authentication.

use crate::tokens::verify_token;
use crate::{Actor, Clock, Store, SystemClock};
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use http::header::{AUTHORIZATION, HOST, ORIGIN, WWW_AUTHENTICATE};
use http::{HeaderMap, StatusCode};
use std::sync::Arc;

pub struct AuthState {
    pub store: Arc<Store>,
    /// The port the server is actually bound to.
    pub port: u16,
}

/// Rejects with 403 if `Host` or a present `Origin` is not local to `port`,
/// with 401 if the bearer token is missing, unknown or revoked; otherwise
/// inserts `Actor::Agent(<token name>)` into the request extensions.
pub async fn layer(State(st): State<Arc<AuthState>>, mut req: Request, next: Next) -> Response {
    if !host_ok(req.headers(), st.port) || !origin_ok(req.headers(), st.port) {
        return (StatusCode::FORBIDDEN, "forbidden host or origin").into_response();
    }
    let Some(token) = bearer(req.headers()) else {
        return unauthorized();
    };
    let store = st.store.clone();
    let verified =
        tokio::task::spawn_blocking(move || verify_token(&store, &token, SystemClock.now())).await;
    match verified {
        Ok(Ok(Some(name))) => {
            req.extensions_mut().insert(Actor::Agent(name));
            next.run(req).await
        }
        Ok(Ok(None)) => unauthorized(),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response(),
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(WWW_AUTHENTICATE, "Bearer")],
        "missing or invalid bearer token",
    )
        .into_response()
}

fn header(headers: &HeaderMap, name: http::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn host_ok(headers: &HeaderMap, port: u16) -> bool {
    header(headers, HOST)
        .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

fn origin_ok(headers: &HeaderMap, port: u16) -> bool {
    if !headers.contains_key(ORIGIN) {
        return true;
    }
    header(headers, ORIGIN).is_some_and(|o| {
        o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}")
    })
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let (scheme, token) = header(headers, AUTHORIZATION)?.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then(|| token.to_string())
}

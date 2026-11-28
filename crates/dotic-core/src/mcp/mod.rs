//! Local MCP server (Streamable HTTP on 127.0.0.1) through which AI agents
//! read and update tasks. Every request is authenticated by `auth::layer`,
//! and every tool calls the `Service` as `Actor::Agent(<token name>)`.

pub mod auth;
pub mod tools;

use crate::service::Service;
use crate::{Result, Store};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Binds `127.0.0.1:port` (0 picks a free port), serves MCP at `/mcp` on
/// the current tokio runtime until `shutdown` is cancelled, and returns the
/// bound address.
///
/// The transport runs stateless (no `Mcp-Session-Id`) with plain JSON
/// responses: each HTTP request is authenticated on its own, so no session
/// state can outlive a revoked token.
pub async fn serve_mcp(
    service: Service,
    store: Arc<Store>,
    port: u16,
    shutdown: CancellationToken,
) -> Result<SocketAddr> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let port = addr.port();

    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_cancellation_token(shutdown.child_token())
        // Defense in depth: `auth::layer` already enforces these exactly.
        .with_allowed_hosts([format!("127.0.0.1:{port}"), format!("localhost:{port}")])
        .with_allowed_origins([
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ]);
    let mcp = StreamableHttpService::new(
        move || Ok(tools::DoticTools::new(service.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    let auth = Arc::new(auth::AuthState { store, port });
    let app = axum::Router::new()
        .route_service("/mcp", mcp)
        .layer(axum::middleware::from_fn_with_state(auth, auth::layer));

    tokio::spawn(async move {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(async move { shutdown.cancelled().await })
            .await;
        if let Err(e) = result {
            eprintln!("mcp server stopped: {e}");
        }
    });
    Ok(addr)
}

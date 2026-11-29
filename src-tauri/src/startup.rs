//! Startup wiring, kept free of Tauri so it can be tested headless: opens the
//! store, starts the scheduler and the MCP server.

use crate::settings::Settings;
use dotic_core::mcp::serve_mcp;
use dotic_core::notify::Notifier;
use dotic_core::scheduler::{Scheduler, ShellRunner, TICK_INTERVAL};
use dotic_core::service::Service;
use dotic_core::{Error, Store, SystemClock};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub const DB_FILE: &str = "auto-dotic.db";

/// The running MCP server, restartable on another port.
pub struct McpServer {
    service: Service,
    store: Arc<Store>,
    shutdown: Mutex<Option<CancellationToken>>,
}

impl McpServer {
    fn new(service: Service, store: Arc<Store>) -> McpServer {
        McpServer {
            service,
            store,
            shutdown: Mutex::new(None),
        }
    }

    /// Serves on `port`; only once the new listener is bound is the
    /// previous server (if any) stopped. On failure the previous server keeps
    /// running. The error is the user-facing message to show in a notification.
    pub async fn start(&self, port: u16) -> Result<SocketAddr, String> {
        let token = CancellationToken::new();
        let addr = serve_mcp(
            self.service.clone(),
            self.store.clone(),
            port,
            token.clone(),
        )
        .await
        .map_err(|e| match e {
            Error::Io(io) if io.kind() == std::io::ErrorKind::AddrInUse => {
                format!("MCP server couldn't start: port {port} is in use")
            }
            e => format!("MCP server couldn't start: {e}"),
        })?;
        let previous = self
            .shutdown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace(token);
        if let Some(t) = previous {
            t.cancel();
        }
        Ok(addr)
    }

    /// Stops the running server (tests shut servers down with it).
    #[cfg(test)]
    pub fn stop(&self) {
        if let Some(t) = self
            .shutdown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            t.cancel();
        }
    }
}

pub struct CoreHandles {
    pub service: Service,
    pub store: Arc<Store>,
    pub mcp: Arc<McpServer>,
    /// Outcome of the initial MCP start; the app keeps running without MCP on error.
    pub mcp_status: Result<SocketAddr, String>,
    #[allow(dead_code)] // Owned for the app's lifetime; never joined.
    pub scheduler: JoinHandle<()>,
}

/// Must run inside a tokio runtime (the scheduler and server are spawned on it).
pub async fn start_core(
    data_dir: &Path,
    settings: &Settings,
    notifier: Arc<dyn Notifier>,
) -> dotic_core::Result<CoreHandles> {
    std::fs::create_dir_all(data_dir)?;
    let store = Arc::new(Store::open(&data_dir.join(DB_FILE))?);
    let service = Service::new(store.clone(), Arc::new(SystemClock));
    let scheduler = Arc::new(Scheduler::new(
        service.clone(),
        Arc::new(ShellRunner),
        notifier,
    ))
    .spawn(TICK_INTERVAL);
    let mcp = Arc::new(McpServer::new(service.clone(), store.clone()));
    let mcp_status = mcp.start(settings.mcp_port).await;
    Ok(CoreHandles {
        service,
        store,
        mcp,
        mcp_status,
        scheduler,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dotic_core::notify::{Notification, Notifier};

    struct NoNotifier;
    impl Notifier for NoNotifier {
        fn notify(&self, _n: Notification) {}
    }

    fn settings(port: u16) -> Settings {
        Settings {
            mcp_port: port,
            launch_at_login: false,
        }
    }

    #[tokio::test]
    async fn start_core_opens_db_and_serves_mcp_requiring_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("nested");
        let core = start_core(&data_dir, &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        assert!(data_dir.join(DB_FILE).exists());
        let addr = core.mcp_status.clone().unwrap();
        let status = reqwest::Client::new()
            .post(format!("http://{addr}/mcp"))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), 401);
        core.mcp.stop();
    }

    #[tokio::test]
    async fn start_core_keeps_running_when_port_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let core = start_core(dir.path(), &settings(port), Arc::new(NoNotifier))
            .await
            .unwrap();
        assert_eq!(
            core.mcp_status.unwrap_err(),
            format!("MCP server couldn't start: port {port} is in use")
        );
        // The core itself still works.
        assert_eq!(core.service.data_fingerprint().unwrap(), (0, 0));
    }

    #[tokio::test]
    async fn mcp_restart_moves_the_server_to_the_new_port() {
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let old = core.mcp_status.unwrap();
        let new = core.mcp.start(0).await.unwrap();
        assert_ne!(old.port(), new.port());
        let http = reqwest::Client::new();
        let st = http.post(format!("http://{new}/mcp")).send().await.unwrap();
        assert_eq!(st.status().as_u16(), 401);
        // The old listener shuts down once cancelled.
        let mut closed = false;
        for _ in 0..50 {
            if http.post(format!("http://{old}/mcp")).send().await.is_err() {
                closed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(closed, "old MCP server still answering");
        core.mcp.stop();
    }

    #[tokio::test]
    async fn failed_port_change_keeps_the_old_server_running() {
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let old = core.mcp_status.clone().unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        assert_eq!(
            core.mcp.start(port).await.unwrap_err(),
            format!("MCP server couldn't start: port {port} is in use")
        );
        // Give a wrongly cancelled server time to shut down.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let st = reqwest::Client::new()
            .post(format!("http://{old}/mcp"))
            .send()
            .await
            .expect("old MCP server must keep answering");
        assert_eq!(st.status().as_u16(), 401);
        core.mcp.stop();
    }
}

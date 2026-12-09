//! The per-run MCP config file handed to a launcher as `{mcp_config}`. It
//! holds the run's plaintext token, so it is private (0600) and removed when
//! the run ends.
use std::io::Write;
use std::path::Path;

/// Writes the config for the auto-dotic MCP server at `127.0.0.1:{port}`,
/// creating the parent folder. On unix the file is created 0600 before any
/// content is written.
pub fn write_config(path: &Path, port: u16, token: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    #[cfg(unix)]
    {
        // An existing file keeps its old mode through `open`.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let content = format!(
        r#"{{"mcpServers":{{"auto-dotic":{{"type":"http","url":"http://127.0.0.1:{port}/mcp","headers":{{"Authorization":"Bearer {token}"}}}}}}}}"#
    );
    file.write_all(content.as_bytes())
}

/// Removes the file; a missing file is fine.
pub fn remove_config(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("launch mcp: removing {} failed: {e}", path.display());
        }
    }
}

/// Deletes every file in the folder (startup: leftovers of a crashed run).
pub fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if e.path().is_file() {
            remove_config(&e.path());
        }
    }
}

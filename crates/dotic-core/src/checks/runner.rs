//! Runs a human-approved shell command with a timeout and output caps.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::RunOutput;

/// Maximum bytes kept per stream (stdout and stderr each).
pub const OUTPUT_CAP: usize = 65_536;

/// Shell used to run commands: `$SHELL`, else `/bin/zsh`, else `/bin/sh`
/// (the last for minimal containers where zsh is not installed).
fn shell() -> String {
    if let Ok(s) = std::env::var("SHELL") {
        if !s.is_empty() {
            return s;
        }
    }
    if Path::new("/bin/zsh").exists() {
        "/bin/zsh".to_string()
    } else {
        "/bin/sh".to_string()
    }
}

/// Reads to EOF, keeping the first `OUTPUT_CAP` bytes in `buf` and discarding
/// the rest (so the child never blocks on a full pipe). Returns true if cut.
async fn read_capped<R: AsyncRead + Unpin>(mut r: R, buf: &mut Vec<u8>) -> bool {
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        match r.read(&mut chunk).await {
            Ok(0) | Err(_) => return truncated,
            Ok(n) => {
                let room = OUTPUT_CAP.saturating_sub(buf.len());
                if n > room {
                    truncated = true;
                }
                buf.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
    }
}

fn error_output(msg: String) -> RunOutput {
    RunOutput {
        exit_code: None,
        stdout: String::new(),
        stderr: msg,
        timed_out: false,
        truncated: false,
    }
}

/// Runs `command` via `$SHELL -lc` in its own process group. On timeout the
/// whole group is SIGKILLed (non-unix: only the child is killed) and the
/// output captured so far is returned with `timed_out = true`.
pub async fn run_command(
    command: &str,
    working_dir: Option<&Path>,
    timeout: Duration,
) -> RunOutput {
    if let Some(dir) = working_dir {
        if !dir.is_dir() {
            return error_output(format!(
                "working directory does not exist: {}",
                dir.display()
            ));
        }
    }

    let mut cmd = Command::new(shell());
    cmd.arg("-lc")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = working_dir {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return error_output(format!("failed to spawn command: {e}")),
    };
    let pid = child.id();
    let mut out_pipe = child.stdout.take().expect("stdout piped");
    let mut err_pipe = child.stderr.take().expect("stderr piped");

    // Buffers live outside the timed future so partial output survives a timeout.
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();

    let finished = tokio::time::timeout(timeout, async {
        tokio::join!(
            read_capped(&mut out_pipe, &mut out_buf),
            read_capped(&mut err_pipe, &mut err_buf),
            child.wait()
        )
    })
    .await;

    let (exit_code, timed_out, truncated) = match finished {
        Ok((out_cut, err_cut, status)) => {
            let code = status.ok().and_then(|s| s.code());
            (code, false, out_cut || err_cut)
        }
        Err(_) => {
            kill_group(&mut child, pid).await;
            // Bytes already read are in the buffers; anything discarded was
            // beyond the cap, but we can't know cheaply, so flag on size only.
            (
                None,
                true,
                out_buf.len() >= OUTPUT_CAP || err_buf.len() >= OUTPUT_CAP,
            )
        }
    };

    RunOutput {
        exit_code,
        stdout: String::from_utf8_lossy(&out_buf).into_owned(),
        stderr: String::from_utf8_lossy(&err_buf).into_owned(),
        timed_out,
        truncated,
    }
}

async fn kill_group(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    {
        if let Some(pid) = pid {
            // SAFETY: plain syscall; the group id equals the child's pid
            // because it was spawned with process_group(0).
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = child.start_kill();
    }
    let _ = child.wait().await;
}

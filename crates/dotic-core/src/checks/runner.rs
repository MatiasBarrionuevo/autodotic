//! Runs a human-approved shell command with a timeout and output caps.

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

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

/// Bytes captured so far from one stream, plus whether anything was cut.
#[derive(Default)]
struct Capture {
    buf: Vec<u8>,
    truncated: bool,
}

/// How long readers may keep draining pipes after the shell has exited or
/// the group was killed (a surviving grandchild could hold them open).
const READ_GRACE: Duration = Duration::from_millis(250);

/// Reads to EOF, keeping the first `OUTPUT_CAP` bytes and discarding the
/// rest (so the child never blocks on a full pipe).
async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: Arc<Mutex<Capture>>) {
    let mut chunk = [0u8; 8192];
    loop {
        match r.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                let mut c = cap.lock().unwrap();
                let room = OUTPUT_CAP.saturating_sub(c.buf.len());
                if n > room {
                    c.truncated = true;
                }
                c.buf.extend_from_slice(&chunk[..n.min(room)]);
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
    run_command_cancellable(command, working_dir, timeout, CancellationToken::new())
        .await
        .0
}

/// Like [`run_command`], and cancelling `cancel` kills the process group the
/// same way a timeout does. The bool is true when the run was cancelled
/// (then `timed_out` is false and `exit_code` is `None`).
pub async fn run_command_cancellable(
    command: &str,
    working_dir: Option<&Path>,
    timeout: Duration,
    cancel: CancellationToken,
) -> (RunOutput, bool) {
    if let Some(dir) = working_dir {
        if !dir.is_dir() {
            return (
                error_output(format!(
                    "working directory does not exist: {}",
                    dir.display()
                )),
                false,
            );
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
        Err(e) => return (error_output(format!("failed to spawn command: {e}")), false),
    };
    let pid = child.id();
    let out_pipe = child.stdout.take().expect("stdout piped");
    let err_pipe = child.stderr.take().expect("stderr piped");

    // Readers run as tasks writing into shared state, so partial output
    // survives a timeout and the exit status never waits on pipe EOF.
    let out_cap = Arc::new(Mutex::new(Capture::default()));
    let err_cap = Arc::new(Mutex::new(Capture::default()));
    let mut out_task = tokio::spawn(read_capped(out_pipe, out_cap.clone()));
    let mut err_task = tokio::spawn(read_capped(err_pipe, err_cap.clone()));

    enum End {
        Exited(Option<i32>),
        TimedOut,
        Cancelled,
    }
    let end = tokio::select! {
        status = child.wait() => End::Exited(status.ok().and_then(|s| s.code())),
        _ = tokio::time::sleep(timeout) => End::TimedOut,
        _ = cancel.cancelled() => End::Cancelled,
    };
    let (exit_code, timed_out, interrupted) = match end {
        End::Exited(code) => {
            // Checks are probes and launches must not outlive their run:
            // reap anything the shell left behind in its group.
            kill_group_signal(pid);
            (code, false, false)
        }
        End::TimedOut => {
            kill_group(&mut child, pid).await;
            (None, true, false)
        }
        End::Cancelled => {
            kill_group(&mut child, pid).await;
            (None, false, true)
        }
    };

    // Let the readers hit EOF briefly, then stop reading.
    let _ = tokio::time::timeout(READ_GRACE, async {
        let _ = (&mut out_task).await;
        let _ = (&mut err_task).await;
    })
    .await;
    out_task.abort();
    err_task.abort();

    let out = out_cap.lock().unwrap();
    let err = err_cap.lock().unwrap();
    let output = RunOutput {
        exit_code,
        stdout: String::from_utf8_lossy(&out.buf).into_owned(),
        stderr: String::from_utf8_lossy(&err.buf).into_owned(),
        timed_out,
        truncated: out.truncated || err.truncated,
    };
    (output, interrupted)
}

/// Best-effort SIGKILL of the child's process group (no-op off unix).
fn kill_group_signal(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: plain syscall; the group id equals the child's pid
        // because it was spawned with process_group(0).
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

async fn kill_group(child: &mut tokio::process::Child, pid: Option<u32>) {
    kill_group_signal(pid);
    #[cfg(not(unix))]
    let _ = child.start_kill();
    let _ = child.wait().await;
}

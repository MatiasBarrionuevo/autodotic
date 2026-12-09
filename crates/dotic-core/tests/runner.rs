#![cfg(unix)]

use dotic_core::checks::runner::{run_command, run_command_cancellable};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const T: Duration = Duration::from_secs(10);

#[tokio::test]
async fn captures_stdout_and_exit_code() {
    let out = run_command("echo hi; exit 3", None, T).await;
    assert_eq!(out.stdout, "hi\n");
    assert_eq!(out.exit_code, Some(3));
    assert!(!out.timed_out);
    assert!(!out.truncated);
}

#[tokio::test]
async fn respects_working_dir() {
    let dir = std::env::temp_dir().join(format!("dotic-runner-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let out = run_command("pwd -P", Some(&dir), T).await;
    assert_eq!(out.stdout.trim(), dir.to_str().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn timeout_kills_process_group() {
    let start = Instant::now();
    let out = run_command("sleep 30.123 & sleep 30.123", None, Duration::from_secs(1)).await;
    assert!(out.timed_out);
    assert_eq!(out.exit_code, None);
    assert!(start.elapsed() < Duration::from_secs(3));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let found = std::process::Command::new("pgrep")
        .args(["-f", "sleep 30.123"])
        .output()
        .unwrap();
    assert!(
        found.stdout.is_empty(),
        "leftover: {}",
        String::from_utf8_lossy(&found.stdout)
    );
}

#[tokio::test]
async fn huge_output_is_capped() {
    let out = run_command("yes | head -c 5000000", None, Duration::from_secs(30)).await;
    assert!(out.stdout.len() <= 65_536);
    assert!(out.truncated);
    assert_eq!(out.exit_code, Some(0));
}

#[tokio::test]
async fn non_utf8_output_does_not_panic() {
    let out = run_command("printf '\\xff\\xfe'", None, T).await;
    assert!(out.stdout.contains('\u{FFFD}'));
    assert_eq!(out.exit_code, Some(0));
}

#[tokio::test]
async fn missing_working_dir_reports_error() {
    let dir = PathBuf::from("/definitely/not/a/dir");
    let out = run_command("echo hi", Some(&dir), T).await;
    assert_eq!(out.exit_code, None);
    assert_eq!(
        out.stderr,
        "working directory does not exist: /definitely/not/a/dir"
    );
}

#[tokio::test]
async fn background_grandchild_does_not_cause_timeout() {
    let start = Instant::now();
    let out = run_command("sleep 5.321 & echo hi", None, T).await;
    assert_eq!(out.exit_code, Some(0));
    assert_eq!(out.stdout, "hi\n");
    assert!(!out.timed_out);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn no_orphans_after_normal_exit() {
    let out = run_command("sleep 30.456 >/dev/null 2>&1 &", None, T).await;
    assert_eq!(out.exit_code, Some(0));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let found = std::process::Command::new("pgrep")
        .args(["-f", "sleep 30.456"])
        .output()
        .unwrap();
    assert!(found.stdout.is_empty());
}

#[tokio::test]
async fn cancellable_run_kills_group_on_cancel() {
    // Cancel only once the command has printed: a login shell (`$SHELL -lc`)
    // can take longer than any fixed delay to start (bash on CI runners).
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("started");
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let watched = marker.clone();
    let fired = tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !watched.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let at = Instant::now();
        trigger.cancel();
        at
    });
    let (out, interrupted) = run_command_cancellable(
        &format!(
            "echo started; touch '{}'; sleep 30.789 & sleep 30.789",
            marker.display()
        ),
        None,
        Duration::from_secs(60),
        cancel,
    )
    .await;
    let cancelled_at = fired.await.unwrap();
    assert!(interrupted);
    assert!(!out.timed_out);
    assert_eq!(out.exit_code, None);
    assert_eq!(out.stdout, "started\n", "output so far is kept");
    assert!(
        cancelled_at.elapsed() < Duration::from_secs(2),
        "the group is killed promptly after cancel"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let found = std::process::Command::new("pgrep")
        .args(["-f", "sleep 30.789"])
        .output()
        .unwrap();
    assert!(found.stdout.is_empty());
}

#[tokio::test]
async fn cancellable_run_not_cancelled_finishes_normally() {
    let (out, interrupted) =
        run_command_cancellable("echo hi", None, T, CancellationToken::new()).await;
    assert!(!interrupted);
    assert_eq!(out.exit_code, Some(0));
    assert_eq!(out.stdout, "hi\n");
}

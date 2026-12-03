//! Git operations behind launch workspaces: validating a repo and creating,
//! checking and removing the detached worktrees agent hand-offs run in. The
//! user's own checkout is never modified.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::checks::runner::{run_prepared, shell, ProcessGroups};
use crate::checks::RunOutput;
use crate::projects::Project;
use crate::service::ProjectInput;

const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs git; a trait so callers can fake it.
#[async_trait]
pub trait Git: Send + Sync {
    async fn git(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> RunOutput;
}

/// Runs `$SHELL -lc 'git "$@"' git <args>` so git sees the user's login
/// environment. Arguments are passed as separate process arguments, never
/// interpolated into shell text.
#[derive(Debug, Clone, Default)]
pub struct ShellGit {
    shell: Option<String>,
}

impl ShellGit {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `shell` instead of the `$SHELL` lookup (for tests).
    pub fn with_shell(shell: impl Into<String>) -> Self {
        Self {
            shell: Some(shell.into()),
        }
    }
}

#[async_trait]
impl Git for ShellGit {
    async fn git(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> RunOutput {
        if let Some(dir) = cwd {
            if !dir.is_dir() {
                return RunOutput {
                    exit_code: None,
                    stdout: String::new(),
                    stderr: format!("working directory does not exist: {}", dir.display()),
                    timed_out: false,
                    truncated: false,
                };
            }
        }
        let mut cmd = Command::new(self.shell.clone().unwrap_or_else(shell));
        cmd.arg("-lc")
            .arg("git \"$@\"")
            .arg("git")
            .args(args)
            // Never block on a credential or editor prompt.
            .env("GIT_TERMINAL_PROMPT", "0")
            // Status checks must not take index.lock while an agent works.
            .env("GIT_OPTIONAL_LOCKS", "0");
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        run_prepared(
            cmd,
            timeout,
            CancellationToken::new(),
            &ProcessGroups::default(),
        )
        .await
        .0
    }
}

const ORIGIN_TIMEOUT: Duration = Duration::from_secs(5);

/// `git -C <repo> remote get-url origin`, run synchronously like `ShellGit`
/// (`$SHELL -lc 'git "$@"' git <args>`, the path passed as an argument, never
/// interpolated into shell text) with a 5 s timeout. The trimmed stdout on
/// exit 0, else `None`.
pub fn origin_url_blocking(repo: &Path) -> Option<String> {
    origin_url_with(&shell(), repo, ORIGIN_TIMEOUT)
}

fn origin_url_with(shell: &str, repo: &Path, timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command as StdCommand, Stdio};
    let mut child = StdCommand::new(shell)
        .arg("-lc")
        .arg("git \"$@\"")
        .arg("git")
        .args(["-C"])
        .arg(repo)
        .args(["remote", "get-url", "origin"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on a thread so a grandchild holding the pipe cannot outlast the timeout.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    let out = rx.recv_timeout(left.max(Duration::from_millis(200))).ok()?;
    let url = String::from_utf8_lossy(&out).trim().to_string();
    (!url.is_empty()).then_some(url)
}

fn ok(o: &RunOutput) -> bool {
    o.exit_code == Some(0) && !o.timed_out
}

/// First non-empty stderr line, else a description of what went wrong.
fn first_err(o: &RunOutput) -> String {
    if o.timed_out {
        return "git timed out".into();
    }
    o.stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("git failed (exit {:?})", o.exit_code))
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap_or("")
}

/// Canonical top level of the repo containing `path`.
pub async fn repo_toplevel(g: &dyn Git, path: &Path) -> Result<PathBuf, String> {
    let o = g
        .git(&["rev-parse", "--show-toplevel"], Some(path), GIT_TIMEOUT)
        .await;
    if !ok(&o) {
        return Err(first_err(&o));
    }
    let top = o.stdout.trim();
    if top.is_empty() {
        return Err("not a git repository".into());
    }
    Path::new(top)
        .canonicalize()
        .map_err(|e| format!("cannot resolve {top}: {e}"))
}

/// The remote's default branch (`main` from `origin/main`).
pub async fn default_base(g: &dyn Git, repo: &Path) -> Result<String, String> {
    let o = g
        .git(
            &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    let name = o.stdout.trim().strip_prefix("refs/remotes/origin/");
    match name {
        Some(n) if ok(&o) && !n.is_empty() => Ok(n.to_string()),
        _ => Err("set a base branch: origin/HEAD is not set".into()),
    }
}

/// Canonicalises the repo path; a blank base branch needs a detectable default
/// (the field is then cleared); a given base is written back trimmed.
pub async fn validate_repo(g: &dyn Git, mut input: ProjectInput) -> Result<ProjectInput, String> {
    let repo = match input.repo_path.as_deref().map(str::trim) {
        Some(r) if !r.is_empty() => r.to_string(),
        _ => return Ok(input),
    };
    let top = repo_toplevel(g, Path::new(&repo)).await?;
    match input.base_branch.as_deref().map(str::trim) {
        Some(b) if !b.is_empty() => {
            check_base(g, &top, b).await?;
            input.base_branch = Some(b.to_string());
        }
        _ => {
            default_base(g, &top).await?;
            input.base_branch = None;
        }
    }
    input.repo_path = Some(s(&top).to_string());
    Ok(input)
}

/// Refuses anything that is not a plain branch name (`main:refs/heads/x`,
/// spaces, `..`, `@{-1}`, a leading `-`, ...), so it is safe as a fetch
/// refspec and as a revision.
pub async fn check_base(g: &dyn Git, repo: &Path, base: &str) -> Result<(), String> {
    let bad = || format!("invalid base branch name: {base:?}");
    if base.is_empty() || base.starts_with('-') {
        return Err(bad());
    }
    let o = g
        .git(
            &["check-ref-format", "--branch", base],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    // `--branch` expands forms like `@{-1}`; only the identical name is plain.
    if ok(&o) && o.stdout.trim_end_matches('\n') == base {
        Ok(())
    } else {
        Err(bad())
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// `<root>/<slug(project.name)>-<project.id>/task-<task id>`.
pub fn worktree_dir(root: &Path, project: &Project, task_id: i64) -> PathBuf {
    root.join(format!("{}-{}", slug(&project.name), project.id))
        .join(format!("task-{task_id}"))
}

/// Creates (or keeps) a detached worktree at `path` from `origin/<base>`,
/// else local `<base>`. Returns the ref used.
pub async fn ensure_worktree(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    base: &str,
) -> Result<String, String> {
    check_base(g, repo, base).await?;
    // Best effort: offline or remote-less repos fall back to the local branch.
    let _ = g
        .git(&["fetch", "origin", base], Some(repo), FETCH_TIMEOUT)
        .await;
    // No `worktree prune` here: it would also drop the records of the user's
    // own worktrees whose folders are missing for now.

    let remote_ref = format!("origin/{base}");
    if path.exists() && is_worktree_of(g, repo, path).await {
        let has_remote = ok(&g
            .git(
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{remote_ref}^{{commit}}"),
                ],
                Some(repo),
                GIT_TIMEOUT,
            )
            .await);
        return Ok(if has_remote {
            remote_ref
        } else {
            base.to_string()
        });
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    // Our own worktree's folder went missing but git still has it registered:
    // `add` refuses that path unless forced. With `--detach`, `--force` only
    // overrides that safeguard, and only for this path.
    let stale = !path.exists() && is_worktree_of(g, repo, path).await;
    let add = |rev: &str| {
        let mut args = vec!["worktree", "add", "--detach"];
        if stale {
            args.push("--force");
        }
        args.push(s(path));
        args.push(rev);
        args.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let run = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        g.git(&args, Some(repo), GIT_TIMEOUT).await
    };
    let first = run(add(&remote_ref)).await;
    if ok(&first) {
        return Ok(remote_ref);
    }
    let second = run(add(base)).await;
    if ok(&second) {
        Ok(base.to_string())
    } else {
        Err(first_err(&second))
    }
}

/// Canonical form of `p`; for a missing path, its canonical parent joined
/// with its name (git records worktrees by their real path).
fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| {
        match (
            p.parent().and_then(|d| d.canonicalize().ok()),
            p.file_name(),
        ) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => p.to_path_buf(),
        }
    })
}

/// Whether `path` is a registered worktree of `repo`.
pub async fn is_worktree_of(g: &dyn Git, repo: &Path, path: &Path) -> bool {
    let o = g
        .git(
            &["worktree", "list", "--porcelain"],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    if !ok(&o) {
        return false;
    }
    let want = canon(path);
    o.stdout
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .any(|p| canon(Path::new(p)) == want)
}

/// What would be lost by deleting the worktree, if anything.
pub async fn unsaved_work(g: &dyn Git, wt: &Path) -> Result<Option<String>, String> {
    let st = g
        .git(&["status", "--porcelain"], Some(wt), GIT_TIMEOUT)
        .await;
    if !ok(&st) {
        return Err(first_err(&st));
    }
    if !st.stdout.trim().is_empty() {
        return Ok(Some("uncommitted changes".into()));
    }
    let rl = g
        .git(
            &["rev-list", "--count", "HEAD", "--not", "--remotes"],
            Some(wt),
            GIT_TIMEOUT,
        )
        .await;
    if !ok(&rl) {
        return Err(first_err(&rl));
    }
    let n: u64 = rl
        .stdout
        .trim()
        .parse()
        .map_err(|_| format!("unexpected rev-list output: {:?}", rl.stdout.trim()))?;
    Ok((n > 0).then(|| format!("{n} unpushed commit(s)")))
}

/// Removes the worktree (refusing dirty ones unless `force`), then prunes.
pub async fn remove_worktree(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    force: bool,
) -> Result<(), String> {
    if path.exists() {
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(s(path));
        let o = g.git(&args, Some(repo), GIT_TIMEOUT).await;
        if !ok(&o) {
            return Err(first_err(&o));
        }
    }
    let o = g.git(&["worktree", "prune"], Some(repo), GIT_TIMEOUT).await;
    if ok(&o) {
        Ok(())
    } else {
        Err(first_err(&o))
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use std::process::Command as C;

    fn git(dir: &Path, args: &[&str]) {
        let st = C::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(st.success());
    }

    #[test]
    fn origin_url_is_trimmed_stdout_on_success() {
        let d = tempfile::tempdir().unwrap();
        git(d.path(), &["init", "-q"]);
        git(
            d.path(),
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        assert_eq!(
            origin_url_with("/bin/sh", d.path(), Duration::from_secs(5)).as_deref(),
            Some("https://github.com/o/r.git")
        );
    }

    #[test]
    fn origin_url_none_without_origin_or_repo() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            origin_url_with("/bin/sh", d.path(), Duration::from_secs(5)),
            None
        );
        git(d.path(), &["init", "-q"]);
        assert_eq!(
            origin_url_with("/bin/sh", d.path(), Duration::from_secs(5)),
            None
        );
        assert_eq!(
            origin_url_with("/bin/sh", &d.path().join("missing"), Duration::from_secs(5)),
            None
        );
    }

    #[test]
    fn origin_url_never_interpolates_the_path_into_shell_text() {
        let d = tempfile::tempdir().unwrap();
        let marker = d.path().join("pwned");
        // Run from inside a dir so the relative `touch pwned` would land in it.
        let evil = d.path().join("a'; touch pwned; '");
        std::fs::create_dir(&evil).unwrap();
        git(&evil, &["init", "-q"]);
        git(
            &evil,
            &["remote", "add", "origin", "https://example.com/o/r.git"],
        );
        assert_eq!(
            origin_url_with("/bin/sh", &evil, Duration::from_secs(5)).as_deref(),
            Some("https://example.com/o/r.git")
        );
        assert!(!marker.exists() && !evil.join("pwned").exists());
    }

    #[test]
    fn origin_url_times_out_and_gives_none() {
        let d = tempfile::tempdir().unwrap();
        let sh = d.path().join("slow.sh");
        std::fs::write(&sh, "#!/bin/sh\nsleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(
            origin_url_with(sh.to_str().unwrap(), d.path(), Duration::from_millis(300)),
            None
        );
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}

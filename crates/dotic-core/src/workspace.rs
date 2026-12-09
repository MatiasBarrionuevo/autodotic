//! Git operations behind launch workspaces: validating a repo and creating,
//! checking and removing the worktrees agent hand-offs run in (on the task's
//! branch; older ones detached). The
//! user's own checkout is never modified.

use std::ffi::OsStr;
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

/// The command text every git call runs through the login shell. `LC_ALL=C`
/// sits in the text, after the profile ran, so no profile can override it:
/// git's messages and records stay untranslated (a killed add's lock reason
/// is "initializing" in every language). `LANGUAGE` is cleared too, though
/// gettext ignores it in the C locale. Paths are bytes to git, so non-ASCII
/// ones are unaffected.
const GIT_CMD: &str = "LC_ALL=C LANGUAGE= git \"$@\"";

/// Runs git; a trait so callers can fake it.
#[async_trait]
pub trait Git: Send + Sync {
    async fn git(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> RunOutput;
}

/// Runs `$SHELL -lc 'LC_ALL=C LANGUAGE= git "$@"' git <args>` so git sees
/// the user's login environment, in the C locale (see [`GIT_CMD`]).
/// Arguments are passed as separate process arguments, never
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
            .arg(GIT_CMD)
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
/// (`$SHELL -lc 'LC_ALL=C LANGUAGE= git "$@"' git <args>`, the path passed
/// as an argument, never interpolated into shell text) with a 5 s timeout. The trimmed stdout on
/// exit 0, else `None`.
pub fn origin_url_blocking(repo: &Path) -> Option<String> {
    origin_url_with(&shell(), repo, ORIGIN_TIMEOUT)
}

fn origin_url_with(shell: &str, repo: &Path, timeout: Duration) -> Option<String> {
    let (ok, out) = git_sync(
        shell,
        &[
            OsStr::new("-C"),
            repo.as_os_str(),
            OsStr::new("remote"),
            OsStr::new("get-url"),
            OsStr::new("origin"),
        ],
        timeout,
    )?;
    let url = out.trim().to_string();
    (ok && !url.is_empty()).then_some(url)
}

/// `git check-ref-format --branch <name>`, run synchronously like
/// `origin_url_blocking` (login shell, C locale, the name as an argument, 5 s
/// timeout). `Some(true)` only when git accepts it and prints exactly `name`
/// (a name such as `@{-1}` is accepted but expands to something else);
/// `Some(false)` when git rejects it; `None` when git couldn't run.
pub fn check_ref_format_blocking(name: &str) -> Option<bool> {
    check_ref_format_with(&shell(), name, ORIGIN_TIMEOUT)
}

fn check_ref_format_with(shell: &str, name: &str, timeout: Duration) -> Option<bool> {
    let (ok, out) = git_sync(
        shell,
        &[
            OsStr::new("check-ref-format"),
            OsStr::new("--branch"),
            OsStr::new(name),
        ],
        timeout,
    )?;
    Some(ok && out.trim_end_matches('\n') == name)
}

/// Runs git through the login shell and returns (exit 0?, stdout); `None` on
/// spawn failure or timeout.
fn git_sync(shell: &str, args: &[&OsStr], timeout: Duration) -> Option<(bool, String)> {
    use std::io::Read;
    use std::process::{Command as StdCommand, Stdio};
    let mut child = StdCommand::new(shell)
        .arg("-lc")
        .arg(GIT_CMD)
        .arg("git")
        .args(args)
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
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    let out = rx.recv_timeout(left.max(Duration::from_millis(200))).ok()?;
    Some((status.success(), String::from_utf8_lossy(&out).into_owned()))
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

/// Refuses anything that is not a plain branch name, like [`check_base`].
async fn check_branch(g: &dyn Git, repo: &Path, branch: &str) -> Result<(), String> {
    check_base(g, repo, branch)
        .await
        .map_err(|_| format!("invalid branch name: {branch:?}"))
}

/// Whether `rev` names a commit: exit 0 yes, 1 no (`--quiet`), anything
/// else (a timeout, a broken repo) an error, never "absent".
async fn has_commit(g: &dyn Git, repo: &Path, rev: &str) -> Result<bool, String> {
    let o = g
        .git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    match o.exit_code {
        Some(0) if !o.timed_out => Ok(true),
        Some(1) if !o.timed_out => Ok(false),
        _ => Err(first_err(&o)),
    }
}

/// The commit `rev` names.
async fn commit_of(g: &dyn Git, repo: &Path, rev: &str) -> Result<String, String> {
    let o = g
        .git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    if ok(&o) && !o.stdout.trim().is_empty() {
        Ok(o.stdout.trim().to_string())
    } else {
        Err(format!("cannot resolve {rev}"))
    }
}

/// `merge-base --is-ancestor a b`: exit 0 yes, 1 no, anything else an error.
async fn is_ancestor(g: &dyn Git, repo: &Path, a: &str, b: &str) -> Result<bool, String> {
    let o = g
        .git(
            &["merge-base", "--is-ancestor", a, b],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    match o.exit_code {
        Some(0) if !o.timed_out => Ok(true),
        Some(1) if !o.timed_out => Ok(false),
        _ => Err(first_err(&o)),
    }
}

/// The worktrees git has registered (missing folders included) whose HEAD
/// is `refs/heads/<branch>`.
async fn holders_of(g: &dyn Git, repo: &Path, branch: &str) -> Result<Vec<Registration>, String> {
    Ok(registrations(g, repo)
        .await?
        .into_iter()
        .filter(|r| r.branch.as_deref() == Some(branch))
        .collect())
}

/// `worktree add` checks files out: big repos need longer than metadata commands.
const ADD_TIMEOUT: Duration = Duration::from_secs(600);

/// How the worktree is added once every check passed.
enum Add {
    /// The existing local branch, as is (`start` names the start point).
    Local { start: String },
    /// The local branch, fast-forwarded to `origin/<branch>` first.
    FastForward { to: String },
    /// A new local branch made by this call from `rev` (`sha`), tracking it
    /// or not.
    New {
        rev: String,
        sha: String,
        track: bool,
        start: String,
    },
}

/// Creates (or keeps) a worktree at `path` on `branch`, never touching the
/// user's checkout or any branch that isn't the task's (§6.4, §6.4a).
/// Returns the start point used.
///
/// - The branch checked out in any other worktree (the user's checkout, a
///   worktree whose folder is missing) fails; it is never forced.
/// - `path` must be our own worktree, missing, or an empty folder: anything
///   else is refused before git runs.
/// - An existing local or `origin/` branch is used only when `ours` (the app
///   made it for this task).
/// - A local branch is never reset: equal to or ahead of `origin/<branch>`
///   it is used as is, strictly behind it is fast-forwarded (it's checked
///   out nowhere), diverged fails.
/// - Only `origin/<branch>`: a new local branch tracking it.
/// - Neither: a new branch from `origin/<base>`, else local `<base>`, not
///   tracking the base.
///
/// `path` must be the app's own worktree folder for the task
/// ([`worktree_dir`]): a half-made worktree (locked "initializing" by a
/// killed add) there is cleared with `remove -f -f` and rebuilt, and the
/// branch it held counts as made for this task. No other path is ever
/// unlocked or force-removed.
///
/// A new branch is created with `update-ref <ref> <sha> <zero>`, which
/// fails if the branch exists, so a branch that appears after the checks is
/// never taken for ours; only then is the worktree added on it.
///
/// A failed `worktree add` is undone: our registration of `path` and its
/// folder are removed, and a branch this call created is deleted only while
/// it still points at the commit it was created on. So a retry starts from
/// the same state and no branch is left without its task.
pub async fn ensure_branch_worktree(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    base: &str,
    branch: &str,
    ours: bool,
) -> Result<String, String> {
    make_branch_worktree(g, repo, path, base, branch, ours)
        .await
        .map(|w| w.start)
}

/// What [`make_branch_worktree`] did, so a caller that can't record the
/// worktree can take it back with [`undo_branch_worktree`].
#[derive(Debug)]
pub struct BranchWorktree {
    /// The start point used.
    pub start: String,
    /// This call added the worktree (rather than keeping ours).
    added: bool,
    /// The branch ref this call created and the commit it was created on.
    created: Option<(String, String)>,
}

/// Removes a worktree [`make_branch_worktree`] just added, and the branch
/// it created while that is still at the commit it was created on. A
/// worktree it kept (it was already there) is left alone.
pub async fn undo_branch_worktree(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    w: &BranchWorktree,
) -> Result<(), String> {
    if !w.added {
        return Ok(());
    }
    let created = w
        .created
        .as_ref()
        .map(|(r, sha)| (r.as_str(), sha.as_str()));
    undo_add(g, repo, path, created).await
}

/// [`ensure_branch_worktree`], telling what it added and created.
pub async fn make_branch_worktree(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    base: &str,
    branch: &str,
    ours: bool,
) -> Result<BranchWorktree, String> {
    check_base(g, repo, base).await?;
    check_branch(g, repo, branch).await?;
    // Best effort: offline or remote-less repos use what they have locally.
    let _ = g
        .git(&["fetch", "origin", base], Some(repo), FETCH_TIMEOUT)
        .await;
    let _ = g
        .git(&["fetch", "origin", branch], Some(repo), FETCH_TIMEOUT)
        .await;

    let local_ref = format!("refs/heads/{branch}");
    let remote_ref = format!("refs/remotes/origin/{branch}");
    let want = canon(path);
    let mut own_holder = false;
    for h in holders_of(g, repo, branch).await? {
        if canon(Path::new(&h.path)) == want {
            own_holder = true;
        } else {
            return Err(format!("branch {branch} is checked out at {}", h.path));
        }
    }
    let mut reg = registration(g, repo, path).await?;
    // A half-made worktree at our own path (an add killed by a timeout or
    // by the app quitting, never undone): it can't be used, so clear it.
    // The branch it holds was put there by the app's own add for this
    // task's folder, so it counts as made for this task.
    let mut ours = ours;
    if reg.as_ref().is_some_and(Registration::half_made) {
        clear_own_registration(g, repo, path, true).await?;
        if path.exists() {
            std::fs::remove_dir_all(path)
                .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
        }
        ours |= own_holder;
        own_holder = false;
        reg = None;
    }
    let registered = reg.is_some();
    if path.exists() {
        if registered {
            // Our own folder is already a worktree: keep it only if it's on the branch.
            return if own_holder {
                Ok(BranchWorktree {
                    start: branch.to_string(),
                    added: false,
                    created: None,
                })
            } else {
                Err(format!(
                    "{} is already a worktree on another branch; remove it first",
                    path.display()
                ))
            };
        }
        let empty = std::fs::read_dir(path)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(format!(
                "{} already exists and isn't a worktree of the repo; move it away",
                path.display()
            ));
        }
    }

    let has_local = has_commit(g, repo, &local_ref).await?;
    let has_remote = has_commit(g, repo, &remote_ref).await?;
    if (has_local || has_remote) && !ours {
        return Err(format!(
            "branch {branch} already exists and wasn't made for this task; rename the task's branch"
        ));
    }

    let add = if has_local && has_remote {
        let local = commit_of(g, repo, &local_ref).await?;
        let remote = commit_of(g, repo, &remote_ref).await?;
        let local_in_remote = is_ancestor(g, repo, &local, &remote).await?;
        let remote_in_local = is_ancestor(g, repo, &remote, &local).await?;
        match (local_in_remote, remote_in_local) {
            (_, true) => Add::Local {
                start: branch.to_string(),
            },
            (true, false) => Add::FastForward { to: remote },
            (false, false) => {
                return Err(format!(
                    "branch {branch} has diverged from origin; reconcile it first"
                ))
            }
        }
    } else if has_local {
        Add::Local {
            start: branch.to_string(),
        }
    } else if has_remote {
        Add::New {
            sha: commit_of(g, repo, &remote_ref).await?,
            rev: remote_ref.clone(),
            track: true,
            start: format!("origin/{branch}"),
        }
    } else {
        let base_remote = format!("refs/remotes/origin/{base}");
        let (rev, start) = if has_commit(g, repo, &base_remote).await? {
            (base_remote, format!("origin/{base}"))
        } else {
            (format!("refs/heads/{base}"), base.to_string())
        };
        Add::New {
            sha: commit_of(g, repo, &rev).await?,
            rev,
            track: false,
            start,
        }
    };

    // Our own worktree's folder went missing but git still has it
    // registered (holding the branch, maybe): drop that registration, ours
    // only, instead of forcing `add`. Nothing else is forced.
    if registered {
        clear_own_registration(g, repo, path, false)
            .await
            .map_err(|e| {
                format!(
                    "cannot clear the stale worktree record of {}: {e}",
                    path.display()
                )
            })?;
    }
    if let Add::FastForward { to } = &add {
        // Strictly behind and checked out nowhere: fast-forward the ref
        // (git itself refuses if a worktree has it checked out).
        let o = g
            .git(&["branch", "-f", "--", branch, to], Some(repo), GIT_TIMEOUT)
            .await;
        if !ok(&o) {
            return Err(format!(
                "cannot fast-forward branch {branch} to origin: {}",
                first_err(&o)
            ));
        }
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let p = s(path).to_string();
    let (start, created) = match &add {
        Add::Local { start } => (start.clone(), None),
        Add::FastForward { .. } => (format!("origin/{branch}"), None),
        Add::New {
            rev,
            sha,
            track,
            start,
        } => {
            create_branch(g, repo, branch, &local_ref, sha).await?;
            let created = Some((local_ref.as_str(), sha.as_str()));
            if *track {
                // Like `worktree add --track -b`: the branch follows
                // origin/<branch>. Never set for the base.
                let o = g
                    .git(
                        &["branch", &format!("--set-upstream-to={rev}"), branch],
                        Some(repo),
                        GIT_TIMEOUT,
                    )
                    .await;
                if !ok(&o) {
                    let err = first_err(&o);
                    return Err(match undo_add(g, repo, path, created).await {
                        Ok(()) => err,
                        Err(e) => format!("{err} (cleanup failed: {e})"),
                    });
                }
            }
            (start.clone(), Some((local_ref.clone(), sha.clone())))
        }
    };
    let o = g
        .git(
            &["worktree", "add", "--", &p, branch],
            Some(repo),
            ADD_TIMEOUT,
        )
        .await;
    if ok(&o) {
        return Ok(BranchWorktree {
            start,
            added: true,
            created,
        });
    }
    let err = first_err(&o);
    let created = created.as_ref().map(|(r, sha)| (r.as_str(), sha.as_str()));
    match undo_add(g, repo, path, created).await {
        Ok(()) => Err(err),
        Err(e) => Err(format!("{err} (cleanup failed: {e})")),
    }
}

/// Creates `local_ref` at `sha` only if it doesn't exist (`update-ref` with
/// the zero id as the old value), so "created by this call" is certain. A
/// branch that exists by now was made by someone else: refused, untouched.
async fn create_branch(
    g: &dyn Git,
    repo: &Path,
    branch: &str,
    local_ref: &str,
    sha: &str,
) -> Result<(), String> {
    let zero = "0".repeat(sha.len());
    let o = g
        .git(
            &[
                "update-ref",
                "-m",
                "auto-dotic: branch for the task's worktree",
                local_ref,
                sha,
                &zero,
            ],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    if ok(&o) {
        return Ok(());
    }
    if has_commit(g, repo, local_ref).await? {
        return Err(format!(
            "branch {branch} already exists and wasn't made for this task; rename the task's branch"
        ));
    }
    Err(first_err(&o))
}

/// Undoes a failed `worktree add` at `path`, which was missing or an empty
/// folder before: removes git's record of it and the folder, then deletes
/// the branch the add created, only while it is still at `created`'s commit
/// (compare-and-delete, so no work on it can be lost).
async fn undo_add(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    created: Option<(&str, &str)>,
) -> Result<(), String> {
    // A git failure here stops the undo: deleting the folder and the branch
    // of a worktree git may still have registered would leave a stale record.
    if let Some(r) = registration(g, repo, path).await? {
        // A killed add leaves it locked "initializing": this call made it.
        clear_own_registration(g, repo, path, r.locked.is_some()).await?;
    }
    if path.exists() {
        std::fs::remove_dir_all(path)
            .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    }
    if let Some((r, sha)) = created {
        if has_commit(g, repo, r).await? {
            let o = g
                .git(&["update-ref", "-d", r, sha], Some(repo), GIT_TIMEOUT)
                .await;
            if !ok(&o) {
                return Err(first_err(&o));
            }
        }
    }
    Ok(())
}

/// Removes git's record (and folder) of the worktree at `path`. Only ever
/// called for the app's own worktree folder of the task being launched:
/// `locked` (a worktree a killed add of ours left locked "initializing", or
/// one this very call made) overrides the lock with `remove -f -f`.
async fn clear_own_registration(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
    locked: bool,
) -> Result<(), String> {
    let mut args = vec!["worktree", "remove", "--force"];
    if locked {
        args.push("--force");
    }
    args.extend(["--", s(path)]);
    let o = g.git(&args, Some(repo), GIT_TIMEOUT).await;
    if ok(&o) {
        Ok(())
    } else {
        Err(first_err(&o))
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

/// Git's record of one worktree, from `worktree list --porcelain -z`.
#[derive(Debug, Clone, Default)]
struct Registration {
    path: String,
    branch: Option<String>,
    /// `Some(reason)` when locked (`""` without a reason).
    locked: Option<String>,
}

impl Registration {
    /// Left by a `worktree add` that was killed (a timeout, the app quitting)
    /// before it finished: git locks a worktree "initializing" while it
    /// checks files out. Its checkout may be partial.
    fn half_made(&self) -> bool {
        self.locked.as_deref() == Some("initializing")
    }
}

/// Every worktree git has registered for `repo`, missing folders included.
async fn registrations(g: &dyn Git, repo: &Path) -> Result<Vec<Registration>, String> {
    let o = g
        .git(
            &["worktree", "list", "--porcelain", "-z"],
            Some(repo),
            GIT_TIMEOUT,
        )
        .await;
    if !ok(&o) {
        return Err(first_err(&o));
    }
    let mut all = Vec::new();
    let mut cur: Option<Registration> = None;
    for field in o.stdout.split('\0') {
        if let Some(p) = field.strip_prefix("worktree ") {
            all.extend(cur.take());
            cur = Some(Registration {
                path: p.to_string(),
                ..Default::default()
            });
        } else if field.is_empty() {
            all.extend(cur.take());
        } else if let Some(r) = cur.as_mut() {
            if let Some(b) = field.strip_prefix("branch refs/heads/") {
                r.branch = Some(b.to_string());
            } else if field == "locked" {
                r.locked = Some(String::new());
            } else if let Some(why) = field.strip_prefix("locked ") {
                r.locked = Some(why.to_string());
            }
        }
    }
    all.extend(cur);
    Ok(all)
}

/// Git's record of the worktree at `path`, if any. A failing git is an error,
/// never "not registered".
async fn registration(
    g: &dyn Git,
    repo: &Path,
    path: &Path,
) -> Result<Option<Registration>, String> {
    let want = canon(path);
    Ok(registrations(g, repo)
        .await?
        .into_iter()
        .find(|r| canon(Path::new(&r.path)) == want))
}

/// Whether `path` is a registered worktree of `repo` (in any state; false
/// when git fails).
pub async fn is_worktree_of(g: &dyn Git, repo: &Path, path: &Path) -> bool {
    matches!(registration(g, repo, path).await, Ok(Some(_)))
}

/// Whether `path` is a registered worktree of `repo` that a launch can run
/// in: not one a killed `worktree add` left half made.
pub async fn is_usable_worktree_of(g: &dyn Git, repo: &Path, path: &Path) -> bool {
    matches!(registration(g, repo, path).await, Ok(Some(r)) if !r.half_made())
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

    #[test]
    fn check_ref_format_accepts_rejects_and_gives_none_without_git() {
        let t = Duration::from_secs(5);
        assert_eq!(
            check_ref_format_with("/bin/sh", "mx/AB-1_fix-it", t),
            Some(true)
        );
        assert_eq!(check_ref_format_with("/bin/sh", "mx/a..b", t), Some(false));
        assert_eq!(
            check_ref_format_with("/bin/sh", "mx/x.lock", t),
            Some(false)
        );
        // Accepted by git, but expands to something else.
        assert_eq!(check_ref_format_with("/bin/sh", "@{-1}", t), Some(false));
        assert_eq!(check_ref_format_with("/nonexistent/shell", "mx/a", t), None);
        assert_eq!(check_ref_format_blocking("mx/ok"), Some(true));
    }

    #[test]
    fn origin_url_works_for_a_non_utf8_repo_path() {
        use std::os::unix::ffi::OsStrExt;
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join(std::ffi::OsStr::from_bytes(b"r\xff"));
        if let Err(e) = std::fs::create_dir(&repo) {
            // Some file systems (macOS APFS) refuse names that aren't valid
            // UTF-8, so such a repo path can't exist there: nothing to test.
            if e.raw_os_error() == Some(libc::EILSEQ) {
                eprintln!("skipped: the file system refuses non-UTF-8 names");
                return;
            }
            panic!("create_dir failed: {e}");
        }
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &["remote", "add", "origin", "https://example.com/o/r.git"],
        );
        assert_eq!(
            origin_url_with("/bin/sh", &repo, Duration::from_secs(5)).as_deref(),
            Some("https://example.com/o/r.git")
        );
    }
}

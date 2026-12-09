#![cfg(unix)]

use dotic_core::projects::Project;
use dotic_core::service::ProjectInput;
use dotic_core::workspace::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git() -> ShellGit {
    ShellGit::with_shell("/bin/sh")
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn tmp(label: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "dotic-wsgit-{label}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p.canonicalize().unwrap()
}

fn config(dir: &Path) {
    sh(dir, &["config", "user.name", "T"]);
    sh(dir, &["config", "user.email", "t@example.com"]);
    sh(dir, &["config", "commit.gpgsign", "false"]);
}

struct Fx {
    base: PathBuf,
    main: PathBuf,
}

/// Bare origin with `main`, a clone on branch `feature` with uncommitted edits.
fn fixture(label: &str) -> Fx {
    let base = tmp(label);
    let origin = base.join("origin.git");
    sh(&base, &["init", "--bare", "-b", "main", "origin.git"]);
    let seed = base.join("seed");
    sh(&base, &["clone", origin.to_str().unwrap(), "seed"]);
    config(&seed);
    sh(&seed, &["checkout", "-b", "main"]);
    std::fs::write(seed.join("a.txt"), "one\n").unwrap();
    sh(&seed, &["add", "."]);
    sh(&seed, &["commit", "-m", "init"]);
    sh(&seed, &["push", "origin", "main"]);
    let main = base.join("main");
    sh(&base, &["clone", origin.to_str().unwrap(), "main"]);
    config(&main);
    sh(&main, &["checkout", "-b", "feature"]);
    std::fs::write(main.join("a.txt"), "edited\n").unwrap();
    std::fs::write(main.join("untracked.txt"), "x\n").unwrap();
    Fx { base, main }
}

#[tokio::test]
async fn worktree_in_path_with_spaces() {
    let fx = fixture("spaces");
    let wt = fx.base.join("a b/it's").join("task-3");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    assert!(wt.join("a.txt").exists());
    assert!(is_worktree_of(&git(), &fx.main, &wt).await);
}

#[tokio::test]
async fn unsaved_work_reports_commits_and_changes() {
    let fx = fixture("unsaved");
    let wt = fx.base.join("wt").join("task-5");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    config_wt(&wt);
    assert_eq!(unsaved_work(&git(), &wt).await.unwrap(), None);
    std::fs::write(wt.join("new.txt"), "n\n").unwrap();
    assert_eq!(
        unsaved_work(&git(), &wt).await.unwrap().as_deref(),
        Some("uncommitted changes")
    );
    sh(&wt, &["add", "."]);
    sh(&wt, &["commit", "-m", "c1"]);
    assert_eq!(
        unsaved_work(&git(), &wt).await.unwrap().as_deref(),
        Some("1 unpushed commit(s)")
    );
    std::fs::write(wt.join("new.txt"), "changed\n").unwrap();
    assert_eq!(
        unsaved_work(&git(), &wt).await.unwrap().as_deref(),
        Some("uncommitted changes")
    );
}

fn config_wt(wt: &Path) {
    config(wt);
}

#[tokio::test]
async fn remove_refuses_dirty_without_force_and_force_removes() {
    let fx = fixture("remove");
    let wt = fx.base.join("wt").join("task-6");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    std::fs::write(wt.join("a.txt"), "dirty\n").unwrap();
    assert!(remove_worktree(&git(), &fx.main, &wt, false).await.is_err());
    assert!(wt.exists());
    remove_worktree(&git(), &fx.main, &wt, true).await.unwrap();
    assert!(!wt.exists());
    assert!(!is_worktree_of(&git(), &fx.main, &wt).await);
    // Already missing: just prunes.
    remove_worktree(&git(), &fx.main, &wt, false).await.unwrap();
}

#[tokio::test]
async fn repo_toplevel_canonicalises() {
    let fx = fixture("top");
    std::fs::create_dir_all(fx.main.join("sub/dir")).unwrap();
    let link = fx.base.join("link");
    std::os::unix::fs::symlink(fx.main.join("sub/dir"), &link).unwrap();
    assert_eq!(repo_toplevel(&git(), &link).await.unwrap(), fx.main);
    assert!(repo_toplevel(&git(), &fx.base.join("seed/../nope"))
        .await
        .is_err());
}

#[tokio::test]
async fn default_base_errors_without_origin_head() {
    let fx = fixture("defbase");
    // Fresh clone of a bare origin with HEAD -> main has origin/HEAD set.
    assert_eq!(default_base(&git(), &fx.main).await.unwrap(), "main");
    sh(&fx.main, &["remote", "set-head", "origin", "-d"]);
    assert_eq!(
        default_base(&git(), &fx.main).await.unwrap_err(),
        "set a base branch: origin/HEAD is not set"
    );
}

#[tokio::test]
async fn validate_repo_canonicalises_and_requires_base() {
    let fx = fixture("validate");
    std::fs::create_dir_all(fx.main.join("sub")).unwrap();
    let input = |repo: &Path, base: Option<&str>| ProjectInput {
        name: "P".into(),
        repo_path: Some(repo.to_str().unwrap().into()),
        base_branch: base.map(Into::into),
        extra_dirs: vec![],
        setup_command: None,
        setup_timeout_secs: None,
        default_launcher_id: None,
        review_agent_work: None,
    };
    let out = validate_repo(&git(), input(&fx.main.join("sub"), Some("")))
        .await
        .unwrap();
    assert_eq!(out.repo_path.as_deref(), Some(fx.main.to_str().unwrap()));
    assert_eq!(out.base_branch.as_deref(), None);
    sh(&fx.main, &["remote", "set-head", "origin", "-d"]);
    assert!(validate_repo(&git(), input(&fx.main, None)).await.is_err());
    assert!(validate_repo(&git(), input(&fx.main, Some("main")))
        .await
        .is_ok());
}

#[tokio::test]
async fn checking_out_main_checkout_branch_in_worktree_fails() {
    let fx = fixture("guard");
    let wt = fx.base.join("wt").join("task-7");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    let out = Command::new("git")
        .args(["checkout", "feature"])
        .current_dir(&wt)
        .output()
        .unwrap();
    assert!(!out.status.success(), "git's guard should refuse");
}

#[test]
fn worktree_dir_slugs_project_name() {
    let now = chrono::Utc::now();
    let p = Project {
        id: 9,
        name: "  My Proj!! v2 ".into(),
        repo_path: None,
        base_branch: None,
        extra_dirs: vec![],
        setup_command: None,
        setup_timeout_secs: 600,
        default_launcher_id: None,
        review_agent_work: false,
        created_at: now,
        updated_at: now,
    };
    assert_eq!(
        worktree_dir(Path::new("/r"), &p, 42),
        PathBuf::from("/r/my-proj-v2-9/task-42")
    );
}

fn local_branches(d: &Path) -> String {
    sh(d, &["branch", "--format=%(refname:short)"])
}

#[tokio::test]
async fn bad_base_names_are_refused_everywhere_without_touching_the_repo() {
    let fx = fixture("badbase");
    let branches = local_branches(&fx.main);
    for (i, bad) in ["main:refs/heads/foo", "a b", "-x", "..", "@{-1}", "a~1", ""]
        .iter()
        .enumerate()
    {
        let wt = fx.base.join("wt").join(format!("bad-{i}"));
        assert!(
            ensure_branch_worktree(&git(), &fx.main, &wt, bad, "dev/w", false)
                .await
                .is_err(),
            "{bad:?}"
        );
        assert!(!wt.exists(), "{bad:?}");
        if !bad.is_empty() {
            let input = ProjectInput {
                name: "P".into(),
                repo_path: Some(fx.main.to_str().unwrap().into()),
                base_branch: Some((*bad).into()),
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            };
            let e = validate_repo(&git(), input).await.unwrap_err();
            assert!(e.contains("invalid base branch"), "{e}");
        }
    }
    assert_eq!(branches, local_branches(&fx.main));
    assert!(sh(&fx.main, &["branch", "--list", "foo"]).is_empty());
    let wt = fx.base.join("wt").join("ok");
    sh(&fx.main, &["branch", "topic/x", "main"]);
    assert_eq!(
        ensure_branch_worktree(&git(), &fx.main, &wt, "topic/x", "dev/w", false)
            .await
            .unwrap(),
        "topic/x"
    );
}

#[tokio::test]
async fn unsaved_work_distinguishes_pushed_and_local_only_commits() {
    let fx = fixture("pushed");
    let wt = fx.base.join("wt").join("task-p");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    config(&wt);
    std::fs::write(wt.join("p.txt"), "p\n").unwrap();
    sh(&wt, &["add", "."]);
    sh(&wt, &["commit", "-m", "local only"]);
    assert_eq!(
        unsaved_work(&git(), &wt).await.unwrap().as_deref(),
        Some("1 unpushed commit(s)")
    );
    sh(&wt, &["push", "origin", "HEAD:refs/heads/pushed"]);
    assert_eq!(unsaved_work(&git(), &wt).await.unwrap(), None);
}

#[tokio::test]
async fn unsaved_work_errors_outside_a_repo() {
    let base = tmp("norepo");
    assert!(unsaved_work(&git(), &base).await.is_err());
}

#[tokio::test]
async fn shell_git_takes_no_optional_locks() {
    // Status checks must not take index.lock while an agent works there.
    let dir = tmp("locks");
    let o = git()
        .git(
            &[
                "-c",
                "alias.lockenv=!printf %s \"${GIT_OPTIONAL_LOCKS-unset}\"",
                "lockenv",
            ],
            Some(&dir),
            std::time::Duration::from_secs(10),
        )
        .await;
    assert_eq!(o.exit_code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "0");
}

#[tokio::test]
async fn ensure_keeps_metadata_of_other_missing_worktrees() {
    let fx = fixture("keep-other");
    // The user's own worktree, on a drive that is unplugged right now.
    let mine = fx.base.join("mine");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "mine",
            mine.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::remove_dir_all(&mine).unwrap();
    let wt = fx.base.join("wt").join("task-9");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", false)
        .await
        .unwrap();
    assert!(
        sh(&fx.main, &["worktree", "list", "--porcelain"]).contains(mine.to_str().unwrap()),
        "the user's worktree is still registered"
    );
    // ... and re-creating our own missing worktree leaves it alone too.
    std::fs::remove_dir_all(&wt).unwrap();
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/w", true)
        .await
        .unwrap();
    assert!(wt.join("a.txt").exists());
    assert!(sh(&fx.main, &["worktree", "list", "--porcelain"]).contains(mine.to_str().unwrap()));
}

// ---- Hand-off on the task's branch (§6.4, §6.4a) ----

fn seed(fx: &Fx) -> PathBuf {
    fx.base.join("seed")
}

/// HEAD, branch and status of the user's checkout: must never change.
fn snapshot(d: &Path) -> (String, String, String, String) {
    (
        sh(d, &["rev-parse", "--abbrev-ref", "HEAD"]),
        sh(d, &["rev-parse", "HEAD"]),
        sh(d, &["status", "--porcelain"]),
        sh(d, &["rev-parse", "feature"]),
    )
}

/// A commit on top of `parent` made without touching any checkout.
fn commit_on(dir: &Path, parent: &str, msg: &str) -> String {
    let tree = format!("{parent}^{{tree}}");
    sh(dir, &["commit-tree", &tree, "-p", parent, "-m", msg])
}

/// Pushes `rev` of the seed clone to origin as `branch`.
fn push_from_seed(fx: &Fx, rev: &str, branch: &str) {
    let refspec = format!("{rev}:refs/heads/{branch}");
    sh(&seed(fx), &["push", "origin", &refspec]);
}

fn ok_git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}

#[tokio::test]
async fn new_branch_from_origin_base() {
    let fx = fixture("br-new");
    let before = snapshot(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/fix-it", false)
        .await
        .unwrap();
    assert_eq!(r, "origin/main");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/fix-it");
    assert_eq!(
        sh(&wt, &["rev-parse", "HEAD"]),
        sh(&fx.main, &["rev-parse", "origin/main"])
    );
    // Not tracking the base: a plain `git push` must never target main.
    assert!(!ok_git(&fx.main, &["config", "branch.dev/fix-it.merge"]));
    assert_eq!(before, snapshot(&fx.main));
}

#[tokio::test]
async fn new_branch_falls_back_to_local_base() {
    let fx = fixture("br-localbase");
    sh(&fx.main, &["branch", "local-only", "main"]);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "local-only", "dev/x", false)
        .await
        .unwrap();
    assert_eq!(r, "local-only");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/x");
}

#[tokio::test]
async fn checked_out_elsewhere_refused() {
    let fx = fixture("br-elsewhere");
    let before = snapshot(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    for ours in [true, false] {
        let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "feature", ours)
            .await
            .unwrap_err();
        assert_eq!(
            e,
            format!("branch feature is checked out at {}", fx.main.display())
        );
    }
    assert!(!wt.exists());
    assert_eq!(before, snapshot(&fx.main));
}

#[tokio::test]
async fn checked_out_in_a_missing_user_worktree_refused() {
    let fx = fixture("br-missing-user");
    let mine = fx.base.join("mine");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "dev/mine",
            mine.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::remove_dir_all(&mine).unwrap();
    let wt = fx.base.join("wt").join("task-1");
    let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/mine", true)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        format!("branch dev/mine is checked out at {}", mine.display())
    );
    assert!(!wt.exists());
}

#[tokio::test]
async fn existing_local_not_ours_refused() {
    let fx = fixture("br-local-notours");
    let extra = commit_on(&fx.main, "main", "mine");
    sh(&fx.main, &["branch", "dev/x", &extra]);
    let wt = fx.base.join("wt").join("task-1");
    let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/x", false)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        "branch dev/x already exists and wasn't made for this task; rename the task's branch"
    );
    assert!(!wt.exists());
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/x"]), extra);
}

#[tokio::test]
async fn remote_branch_not_ours_is_refused() {
    let fx = fixture("br-remote-notours");
    push_from_seed(&fx, "main", "dev/remote");
    let wt = fx.base.join("wt").join("task-1");
    let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/remote", false)
        .await
        .unwrap_err();
    assert!(
        e.contains("already exists and wasn't made for this task"),
        "{e}"
    );
    assert!(!wt.exists());
    assert!(!ok_git(
        &fx.main,
        &["rev-parse", "--verify", "--quiet", "refs/heads/dev/remote"]
    ));
}

#[tokio::test]
async fn remote_branch_from_own_earlier_workspace_is_reused() {
    let fx = fixture("br-remote-ours");
    let s = seed(&fx);
    let pushed = commit_on(&s, "main", "agent work");
    push_from_seed(&fx, &pushed, "dev/remote");
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/remote", true)
        .await
        .unwrap();
    assert_eq!(r, "origin/dev/remote");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/remote");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), pushed);
    assert_eq!(
        sh(&wt, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/dev/remote"
    );
}

#[tokio::test]
async fn local_behind_is_fast_forwarded() {
    let fx = fixture("br-behind");
    sh(&fx.main, &["branch", "dev/b", "main"]);
    let ahead = commit_on(&seed(&fx), "main", "remote work");
    push_from_seed(&fx, &ahead, "dev/b");
    let before = snapshot(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/b", true)
        .await
        .unwrap();
    assert_eq!(r, "origin/dev/b");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/b");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), ahead);
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/b"]), ahead);
    assert_eq!(before, snapshot(&fx.main));
}

#[tokio::test]
async fn local_ahead_used_as_is() {
    let fx = fixture("br-ahead");
    push_from_seed(&fx, "main", "dev/a");
    sh(&fx.main, &["fetch", "origin"]);
    let extra = commit_on(&fx.main, "origin/dev/a", "local work");
    sh(&fx.main, &["branch", "dev/a", &extra]);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/a", true)
        .await
        .unwrap();
    assert_eq!(r, "dev/a");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/a");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), extra);
}

#[tokio::test]
async fn equal_local_and_remote_used() {
    let fx = fixture("br-equal");
    push_from_seed(&fx, "main", "dev/e");
    sh(&fx.main, &["fetch", "origin"]);
    sh(&fx.main, &["branch", "dev/e", "origin/dev/e"]);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/e", true)
        .await
        .unwrap();
    assert_eq!(r, "dev/e");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/e");
}

#[tokio::test]
async fn diverged_refused() {
    let fx = fixture("br-diverged");
    let local = commit_on(&fx.main, "main", "local work");
    sh(&fx.main, &["branch", "dev/d", &local]);
    let remote = commit_on(&seed(&fx), "main", "remote work");
    push_from_seed(&fx, &remote, "dev/d");
    let wt = fx.base.join("wt").join("task-1");
    let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/d", true)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        "branch dev/d has diverged from origin; reconcile it first"
    );
    assert!(!wt.exists());
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/d"]), local);
}

#[tokio::test]
async fn local_branch_never_reset() {
    let fx = fixture("br-noreset");
    let extra = commit_on(&fx.main, "main", "agent work, never pushed");
    sh(&fx.main, &["branch", "dev/keep", &extra]);
    let wt = fx.base.join("wt").join("task-1");
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/keep", true)
        .await
        .unwrap();
    assert_eq!(r, "dev/keep");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), extra);
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/keep"]), extra);
}

#[tokio::test]
async fn own_missing_branch_worktree_is_recreated_on_its_branch() {
    let fx = fixture("br-recreate");
    let wt = fx.base.join("wt").join("task-1");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/r", false)
        .await
        .unwrap();
    config_wt(&wt);
    sh(&wt, &["commit", "--allow-empty", "-m", "agent work"]);
    let extra = sh(&wt, &["rev-parse", "HEAD"]);
    std::fs::remove_dir_all(&wt).unwrap();
    // Still registered (our own path) and holding the branch.
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/r", true)
        .await
        .unwrap();
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/r");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), extra);
}

#[tokio::test]
async fn bad_branch_names_are_refused_without_touching_the_repo() {
    let fx = fixture("br-bad");
    let before = local_branches(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    for bad in [
        "",
        "-f",
        "--force",
        "a..b",
        "x:refs/heads/main",
        "@{-1}",
        "a b",
    ] {
        assert!(
            ensure_branch_worktree(&git(), &fx.main, &wt, "main", bad, true)
                .await
                .is_err(),
            "{bad:?} accepted"
        );
    }
    assert!(!wt.exists());
    assert_eq!(before, local_branches(&fx.main));
}

// ---- Failed adds leave nothing half-made (fix round 1) ----

/// Real git, except that the first `worktree add` runs `before` (real git,
/// in the repo) and then fails as if it timed out, optionally after really
/// running the add.
struct FailAdd {
    inner: ShellGit,
    run_add: bool,
    after: fn(&Path, &[&str]),
    armed: std::sync::atomic::AtomicBool,
    /// After the add, `worktree list` fails.
    break_list: bool,
    list_broken: std::sync::atomic::AtomicBool,
}

impl FailAdd {
    fn new(run_add: bool, after: fn(&Path, &[&str])) -> Self {
        Self {
            inner: git(),
            run_add,
            after,
            armed: true.into(),
            break_list: false,
            list_broken: false.into(),
        }
    }
}

#[async_trait::async_trait]
impl Git for FailAdd {
    async fn git(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
        timeout: std::time::Duration,
    ) -> dotic_core::checks::RunOutput {
        if args.starts_with(&["worktree", "add"])
            && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            if self.run_add {
                self.inner.git(args, cwd, timeout).await;
            }
            (self.after)(cwd.unwrap(), args);
            if self.break_list {
                self.list_broken
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            return dotic_core::checks::RunOutput {
                exit_code: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: true,
                truncated: false,
            };
        }
        if args.starts_with(&["worktree", "list"])
            && self.list_broken.load(std::sync::atomic::Ordering::SeqCst)
        {
            return dotic_core::checks::RunOutput {
                exit_code: Some(128),
                stdout: String::new(),
                stderr: "fatal: simulated list failure".into(),
                timed_out: false,
                truncated: false,
            };
        }
        self.inner.git(args, cwd, timeout).await
    }
}

fn nothing(_: &Path, _: &[&str]) {}

/// The add fails after the branch was created. (Git 2.43's `worktree add
/// -b` into a non-empty folder creates the branch, then fails; the app now
/// creates the branch itself with `update-ref` before the add.)
fn create_branch_only(repo: &Path, args: &[&str]) {
    if let Some(i) = args.iter().position(|a| *a == "-b") {
        let rev = args.last().unwrap();
        sh(repo, &["branch", "--no-track", args[i + 1], rev]);
    }
}

fn has_branch(repo: &Path, b: &str) -> bool {
    ok_git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{b}"),
        ],
    )
}

#[tokio::test]
async fn non_empty_folder_at_path_refused_before_git() {
    let fx = fixture("br-nonempty");
    let wt = fx.base.join("wt").join("task-1");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("keep.txt"), "mine\n").unwrap();
    let e = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/n", false)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        format!(
            "{} already exists and isn't a worktree of the repo; move it away",
            wt.display()
        )
    );
    assert!(!has_branch(&fx.main, "dev/n"), "no branch left behind");
    assert_eq!(
        std::fs::read_to_string(wt.join("keep.txt")).unwrap(),
        "mine\n"
    );
    // Moved away: the retry works, the branch still counts as new.
    std::fs::remove_dir_all(&wt).unwrap();
    std::fs::create_dir_all(&wt).unwrap(); // an empty folder is fine
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/n", false)
        .await
        .unwrap();
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/n");
}

#[tokio::test]
async fn branch_created_but_add_failed_is_undone_and_retry_works() {
    let fx = fixture("br-undo-branch");
    let wt = fx.base.join("wt").join("task-1");
    let g = FailAdd::new(false, create_branch_only);
    assert!(
        ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/u", false)
            .await
            .is_err()
    );
    assert!(!has_branch(&fx.main, "dev/u"), "the branch it made is gone");
    assert!(!wt.exists());
    // The retry sees a new branch again (not "wasn't made for this task").
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/u", false)
        .await
        .unwrap();
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/u");
}

#[tokio::test]
async fn timed_out_add_leaves_no_registration_folder_or_branch() {
    let fx = fixture("br-undo-timeout");
    let before = snapshot(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    let g = FailAdd::new(true, nothing);
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/t", false)
        .await
        .unwrap_err();
    assert_eq!(e, "git timed out");
    assert!(!is_worktree_of(&git(), &fx.main, &wt).await);
    assert!(!wt.exists());
    assert!(!has_branch(&fx.main, "dev/t"));
    assert_eq!(before, snapshot(&fx.main));
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/t", false)
        .await
        .unwrap();
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/t");
}

/// Something committed on the new branch before the add "failed".
fn commit_in_new_worktree(_repo: &Path, args: &[&str]) {
    let wt = Path::new(args[args.iter().position(|a| *a == "--").unwrap() + 1]);
    config(wt);
    sh(wt, &["commit", "--allow-empty", "-m", "work"]);
}

#[tokio::test]
async fn undo_never_deletes_a_branch_that_moved() {
    let fx = fixture("br-undo-moved");
    let wt = fx.base.join("wt").join("task-1");
    let g = FailAdd::new(true, commit_in_new_worktree);
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/m", false)
        .await
        .unwrap_err();
    assert!(e.contains("cleanup failed"), "{e}");
    assert!(has_branch(&fx.main, "dev/m"), "work on it is kept");
    assert_ne!(
        sh(&fx.main, &["rev-parse", "dev/m"]),
        sh(&fx.main, &["rev-parse", "origin/main"])
    );
}

#[tokio::test]
async fn failed_add_of_existing_branch_keeps_the_branch() {
    let fx = fixture("br-undo-local");
    let extra = commit_on(&fx.main, "main", "agent work");
    sh(&fx.main, &["branch", "dev/k", &extra]);
    let wt = fx.base.join("wt").join("task-1");
    let g = FailAdd::new(true, nothing);
    assert!(
        ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/k", true)
            .await
            .is_err()
    );
    assert!(!is_worktree_of(&git(), &fx.main, &wt).await);
    assert!(!wt.exists());
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/k"]), extra);
}

#[tokio::test]
async fn behind_branch_held_by_own_stale_registration_is_fast_forwarded() {
    let fx = fixture("br-stale-behind");
    let wt = fx.base.join("wt").join("task-1");
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/sb", false)
        .await
        .unwrap();
    std::fs::remove_dir_all(&wt).unwrap();
    let ahead = commit_on(&seed(&fx), "main", "pushed from elsewhere");
    push_from_seed(&fx, &ahead, "dev/sb");
    let mine = fx.base.join("mine");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "user-wt",
            mine.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::remove_dir_all(&mine).unwrap();
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/sb", true)
        .await
        .unwrap();
    assert_eq!(r, "origin/dev/sb");
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), ahead);
    // Only our own stale record was dropped.
    assert!(sh(&fx.main, &["worktree", "list", "--porcelain"]).contains(mine.to_str().unwrap()));
}

// ---- Killed adds: worktrees left locked "initializing" (fix round 2) ----

fn new_worktree_path<'a>(args: &[&'a str]) -> &'a Path {
    Path::new(args[args.iter().position(|a| *a == "--").unwrap() + 1])
}

/// What git leaves when its `worktree add` is killed mid-checkout: the
/// worktree registered, locked "initializing", files partly checked out.
fn half_made(repo: &Path, wt: &Path) {
    sh(
        repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "initializing",
            wt.to_str().unwrap(),
        ],
    );
    let _ = std::fs::remove_file(wt.join("a.txt"));
}

fn lock_like_a_killed_add(repo: &Path, args: &[&str]) {
    half_made(repo, new_worktree_path(args));
}

#[tokio::test]
async fn killed_add_left_locked_is_fully_undone() {
    let fx = fixture("br-killed");
    let before = snapshot(&fx.main);
    let wt = fx.base.join("wt").join("task-1");
    let g = FailAdd::new(true, lock_like_a_killed_add);
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/k", false)
        .await
        .unwrap_err();
    assert_eq!(e, "git timed out", "the undo itself succeeded");
    assert!(!is_worktree_of(&git(), &fx.main, &wt).await);
    assert!(!wt.exists());
    assert!(!has_branch(&fx.main, "dev/k"));
    assert_eq!(before, snapshot(&fx.main));
    ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/k", false)
        .await
        .unwrap();
    assert!(wt.join("a.txt").exists());
}

#[tokio::test]
async fn half_made_worktree_left_by_a_crash_is_rebuilt_not_reused() {
    let fx = fixture("br-halfmade");
    // The user's own worktree, locked the same way: must stay untouched.
    let mine = fx.base.join("mine");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "user-wt",
            mine.to_str().unwrap(),
            "main",
        ],
    );
    half_made(&fx.main, &mine);
    // The app quit while adding our worktree: no undo ran.
    let wt = fx.base.join("wt").join("task-1");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "dev/h",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    half_made(&fx.main, &wt);
    assert!(!is_usable_worktree_of(&git(), &fx.main, &wt).await);
    let r = ensure_branch_worktree(&git(), &fx.main, &wt, "main", "dev/h", false)
        .await
        .unwrap();
    assert_eq!(r, "dev/h");
    assert!(wt.join("a.txt").exists(), "checked out in full");
    assert_eq!(sh(&wt, &["symbolic-ref", "HEAD"]), "refs/heads/dev/h");
    assert!(is_usable_worktree_of(&git(), &fx.main, &wt).await);
    let list = sh(&fx.main, &["worktree", "list", "--porcelain"]);
    assert!(list.contains(mine.to_str().unwrap()), "{list}");
    assert_eq!(list.matches("locked initializing").count(), 1, "{list}");
    assert!(mine.exists() && !mine.join("a.txt").exists());
}

#[tokio::test]
async fn undo_stops_when_git_cannot_list_worktrees() {
    let fx = fixture("br-undo-nolist");
    let wt = fx.base.join("wt").join("task-1");
    let mut g = FailAdd::new(true, nothing);
    g.break_list = true;
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/l", false)
        .await
        .unwrap_err();
    assert!(
        e.contains("cleanup failed: fatal: simulated list failure"),
        "{e}"
    );
    // Nothing deleted behind git's back: the record, folder and branch stay
    // together for the next launch to deal with.
    assert!(is_worktree_of(&git(), &fx.main, &wt).await);
    assert!(wt.join("a.txt").exists());
    assert!(has_branch(&fx.main, "dev/l"));
}

// ---- Git runs in the C locale whatever the user's profile says (fix round 3) ----

/// A "login shell" whose profile switches to a translated locale, the way a
/// user's ~/.profile might, then runs the command it was given.
fn localized_shell(dir: &Path) -> ShellGit {
    use std::os::unix::fs::PermissionsExt;
    let sh_path = dir.join("es-shell.sh");
    std::fs::write(
        &sh_path,
        "#!/bin/sh\nexport LC_ALL=es_AR.UTF-8 LANG=es_AR.UTF-8 LANGUAGE=es:de LC_MESSAGES=es_AR.UTF-8\nexec /bin/sh \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&sh_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    ShellGit::with_shell(sh_path.to_str().unwrap())
}

#[tokio::test]
async fn shell_git_runs_git_in_the_c_locale_over_a_localized_profile() {
    let fx = fixture("locale-env");
    let g = localized_shell(&fx.base);
    // An alias runs through a shell with git's own environment.
    let o = g
        .git(
            &["-c", "alias.probe=!env", "probe"],
            Some(&fx.main),
            std::time::Duration::from_secs(30),
        )
        .await;
    assert_eq!(o.exit_code, Some(0), "{}", o.stderr);
    let env: Vec<&str> = o.stdout.lines().collect();
    assert!(env.contains(&"LC_ALL=C"), "{env:?}");
    // gettext ignores LANGUAGE in the C locale; it's cleared anyway.
    assert!(
        !env.iter()
            .any(|l| l.starts_with("LANGUAGE=") && *l != "LANGUAGE="),
        "{env:?}"
    );
}

#[tokio::test]
async fn half_made_detected_and_non_ascii_paths_work_under_a_localized_profile() {
    let fx = fixture("locale-wt");
    let g = localized_shell(&fx.base);
    let wt = fx.base.join("añoñandú wt").join("task-1");
    sh(
        &fx.main,
        &[
            "worktree",
            "add",
            "-b",
            "dev/h",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    half_made(&fx.main, &wt);
    assert!(is_worktree_of(&g, &fx.main, &wt).await);
    assert!(!is_usable_worktree_of(&g, &fx.main, &wt).await);
    ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/h", false)
        .await
        .unwrap();
    assert!(wt.join("a.txt").exists());
    assert!(is_usable_worktree_of(&g, &fx.main, &wt).await);
}

// ---- Branch creation is atomic; git failures are never "absent" (final review) ----

/// Real git, except that just before the call that would create the branch
/// (`update-ref` without `-d`, or a `worktree add`), the user makes the same
/// branch at the base commit by hand.
struct BranchAppears {
    inner: ShellGit,
    branch: &'static str,
    armed: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Git for BranchAppears {
    async fn git(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
        timeout: std::time::Duration,
    ) -> dotic_core::checks::RunOutput {
        let creates = (args.first() == Some(&"update-ref") && !args.contains(&"-d"))
            || args.starts_with(&["worktree", "add"]);
        if creates && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            sh(
                cwd.unwrap(),
                &["branch", "--no-track", self.branch, "origin/main"],
            );
        }
        self.inner.git(args, cwd, timeout).await
    }
}

#[tokio::test]
async fn branch_appearing_after_the_checks_is_never_deleted() {
    let fx = fixture("br-appears");
    let wt = fx.base.join("wt").join("task-1");
    let g = BranchAppears {
        inner: git(),
        branch: "dev/race",
        armed: true.into(),
    };
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/race", false)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        "branch dev/race already exists and wasn't made for this task; rename the task's branch"
    );
    // Same commit as the one the app would have created it on: still kept.
    assert!(has_branch(&fx.main, "dev/race"), "the user's branch stays");
    assert_eq!(
        sh(&fx.main, &["rev-parse", "dev/race"]),
        sh(&fx.main, &["rev-parse", "origin/main"])
    );
    assert!(!wt.exists());
    assert!(!is_worktree_of(&git(), &fx.main, &wt).await);
}

/// Real git, except that looking up `refs/heads/<branch>` fails like a
/// broken repo or a timeout would (not "absent").
struct RevParseFails {
    inner: ShellGit,
}

#[async_trait::async_trait]
impl Git for RevParseFails {
    async fn git(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
        timeout: std::time::Duration,
    ) -> dotic_core::checks::RunOutput {
        if args.first() == Some(&"rev-parse")
            && args.iter().any(|a| a.starts_with("refs/heads/dev/"))
        {
            return dotic_core::checks::RunOutput {
                exit_code: Some(128),
                stdout: String::new(),
                stderr: "fatal: simulated rev-parse failure".into(),
                timed_out: false,
                truncated: false,
            };
        }
        self.inner.git(args, cwd, timeout).await
    }
}

#[tokio::test]
async fn failing_branch_lookup_is_an_error_not_absent() {
    let fx = fixture("br-revparse");
    let extra = commit_on(&fx.main, "main", "mine");
    sh(&fx.main, &["branch", "dev/mine", &extra]);
    let wt = fx.base.join("wt").join("task-1");
    let g = RevParseFails { inner: git() };
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/mine", false)
        .await
        .unwrap_err();
    assert_eq!(e, "fatal: simulated rev-parse failure");
    assert_eq!(sh(&fx.main, &["rev-parse", "dev/mine"]), extra);
    assert!(!wt.exists());
    let e = ensure_branch_worktree(&g, &fx.main, &wt, "main", "dev/new", false)
        .await
        .unwrap_err();
    assert_eq!(e, "fatal: simulated rev-parse failure");
    assert!(!has_branch(&fx.main, "dev/new"));
    assert!(!wt.exists());
}

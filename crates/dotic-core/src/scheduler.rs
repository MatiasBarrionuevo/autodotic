//! The 15 s tick: expires stale claims, fires one-shot reminders, starts
//! due, human-approved checks with edge-triggered notifications, launches
//! due hand-offs and polls one due GitHub PR. Each check, launch and poll
//! runs in its own task, so a slow command never delays reminders, claim
//! expiry or other checks.

use crate::checks::runner::{run_command, run_command_tracked, ProcessGroups};
use crate::checks::{evaluate, evaluate_each, Check, CheckDef, CheckRole, NotifyMode, RunOutput, TestOutcome};
use crate::launch_mcp::{remove_config, write_config};
use crate::launchers::LaunchTrigger;
use crate::notify::{Level, Levels, Notification, Notifier, NotifyKind};
use crate::projects::TaskWorkspace;
use crate::prs::Gh;
use crate::service::{
    failure_reason, refusal_reason, CheckHandoff, HandoffTicket, LaunchMcp, LaunchOutcome, Service,
    WorkspacePlan,
};
use crate::workspace::{self, Git};
use crate::{Actor, Error, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Above this many pop-ups of one kind and level in a tick, send one summary.
pub const MAX_INDIVIDUAL_NOTIFICATIONS: usize = 3;

/// Short, single-line description of what a check runs, for notifications.
fn describe_command(check: &Check) -> String {
    match &check.def.command {
        None => "a reminder (no command)".into(),
        Some(cmd) => {
            let line = cmd.lines().next().unwrap_or("").trim();
            let short: String = line.chars().take(80).collect();
            if short.len() < cmd.trim().len() {
                format!("{short}…")
            } else {
                short
            }
        }
    }
}

pub use crate::checks::{alert_decision, AlertDecision};

pub const TICK_INTERVAL: Duration = Duration::from_secs(15);

#[async_trait]
pub trait CommandRunner: Send + Sync {
    async fn run(&self, cmd: &str, dir: Option<&Path>, timeout: Duration) -> RunOutput;

    /// Like `run`, stopped when `cancel` fires; the bool says it was.
    async fn run_cancellable(
        &self,
        cmd: &str,
        dir: Option<&Path>,
        timeout: Duration,
        cancel: CancellationToken,
        _groups: &ProcessGroups,
    ) -> (RunOutput, bool) {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => (interrupted_output(), true),
            out = self.run(cmd, dir, timeout) => (out, false),
        }
    }
}

/// Runs commands for real via `run_command`.
pub struct ShellRunner;

#[async_trait]
impl CommandRunner for ShellRunner {
    async fn run(&self, cmd: &str, dir: Option<&Path>, timeout: Duration) -> RunOutput {
        run_command(cmd, dir, timeout).await
    }

    async fn run_cancellable(
        &self,
        cmd: &str,
        dir: Option<&Path>,
        timeout: Duration,
        cancel: CancellationToken,
        groups: &ProcessGroups,
    ) -> (RunOutput, bool) {
        run_command_tracked(cmd, dir, timeout, cancel, groups).await
    }
}

/// Scripted runner for tests: returns the given exit codes (or full outputs)
/// in order, then repeats the last one (exit 0 when none were given).
/// Optionally sleeps (tokio time) before answering.
#[cfg(feature = "testing")]
pub struct FakeRunner {
    codes: Vec<i32>,
    outputs: Vec<RunOutput>,
    delay: Option<Duration>,
    calls: std::sync::atomic::AtomicUsize,
    finished: std::sync::atomic::AtomicUsize,
    commands: Mutex<Vec<String>>,
    dirs: Mutex<Vec<Option<PathBuf>>>,
}

#[cfg(feature = "testing")]
impl FakeRunner {
    pub fn with_exit_codes(codes: &[i32]) -> Self {
        Self {
            codes: codes.to_vec(),
            outputs: Vec::new(),
            delay: None,
            calls: Default::default(),
            finished: Default::default(),
            commands: Default::default(),
            dirs: Default::default(),
        }
    }

    /// Returns these outputs verbatim, in order, then repeats the last.
    pub fn with_outputs(outputs: Vec<RunOutput>) -> Self {
        Self {
            outputs,
            ..Self::with_exit_codes(&[])
        }
    }

    /// Each run sleeps this long (tokio time) before returning.
    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Runs started so far.
    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Runs that returned so far.
    pub fn finished(&self) -> usize {
        self.finished.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Every command it was asked to run, in order.
    pub fn commands(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// The working directory of every run, in order.
    pub fn dirs(&self) -> Vec<Option<PathBuf>> {
        self.dirs.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

#[cfg(feature = "testing")]
#[async_trait]
impl CommandRunner for FakeRunner {
    async fn run(&self, cmd: &str, dir: Option<&Path>, _timeout: Duration) -> RunOutput {
        self.commands
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(cmd.to_string());
        self.dirs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(dir.map(Path::to_path_buf));
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(d) = self.delay {
            tokio::time::sleep(d).await;
        }
        let out = if let Some(o) = self.outputs.get(n).or(self.outputs.last()) {
            o.clone()
        } else {
            let code = self
                .codes
                .get(n)
                .or(self.codes.last())
                .copied()
                .unwrap_or(0);
            RunOutput {
                exit_code: Some(code),
                stdout: format!("run {n} exit {code}"),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            }
        };
        self.finished
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        out
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    pub runs: usize,
    pub notifications: usize,
    pub expired_claims: usize,
    /// Hand-off launches (time and ready) that ran to an outcome.
    pub launches: usize,
}

/// One tick: what it did synchronously (claims, reminders) and the check
/// runs and launches it started.
pub struct Tick {
    pub report: TickReport,
    pub checks: Vec<(i64, JoinHandle<Option<RunOutcome>>)>,
    /// Hand-off launches (time and ready), by task id.
    pub launches: Vec<(i64, JoinHandle<LaunchOutcome>)>,
    /// Workspace cleanups, by workspace id.
    pub cleanups: Vec<(i64, JoinHandle<()>)>,
    /// The PR poll this tick started, by URL.
    pub pr_poll: Option<(String, JoinHandle<()>)>,
}

impl Tick {
    /// Waits for the check runs and launches this tick started and adds them
    /// to the report.
    pub async fn finish(self) -> TickReport {
        let mut report = self.report;
        for (id, handle) in self.checks {
            match handle.await {
                Ok(Some(o)) => {
                    report.runs += 1;
                    report.notifications += usize::from(o.notified);
                }
                Ok(None) => {}
                Err(e) => eprintln!("scheduler: check {id} task failed: {e}"),
            }
        }
        for (id, handle) in self.launches {
            match handle.await {
                Ok(_) => report.launches += 1,
                Err(e) => eprintln!("scheduler: launch for #{id} failed: {e}"),
            }
        }
        for (id, handle) in self.cleanups {
            if let Err(e) = handle.await {
                eprintln!("scheduler: cleanup of workspace {id} failed: {e}");
            }
        }
        if let Some((url, handle)) = self.pr_poll {
            if let Err(e) = handle.await {
                eprintln!("scheduler: polling {url} failed: {e}");
            }
        }
        report
    }
}

/// What a single executed check did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    /// A pop-up was shown (a Quiet or Off run notifies without one).
    pub notified: bool,
}

pub struct Scheduler {
    service: Service,
    runner: Arc<dyn CommandRunner>,
    notifier: Arc<dyn Notifier>,
    running: Mutex<HashSet<i64>>,
    /// Cancelled by `shutdown`: running launches are killed.
    cancel: CancellationToken,
    /// Process groups of in-flight launches, killed synchronously on shutdown.
    groups: ProcessGroups,
    /// Git and the worktrees root; `None` until `with_workspaces`.
    workspaces: Option<(Arc<dyn Git>, PathBuf)>,
    mcp_port: Option<Arc<dyn Fn() -> u16 + Send + Sync>>,
    /// Workspaces a cleanup is working on.
    cleaning: Mutex<HashSet<i64>>,
    /// `gh` and the PR poll interval in minutes (read at each tick); `None`
    /// until `with_gh`, and then no PR is polled.
    gh: Option<(Arc<dyn Gh>, PollMinutes)>,
    /// Set while a PR poll runs, so `gh` processes never overlap.
    polling: AtomicBool,
    /// The level of each notification kind, read at each delivery.
    levels: LevelsFn,
    /// When the Activity list was last pruned; `None` until the first tick.
    last_prune: Mutex<Option<DateTime<Utc>>>,
}

/// Reads the current notification levels (Settings can change them live).
pub type LevelsFn = Arc<dyn Fn() -> Levels + Send + Sync>;

/// Activity rows older than this are pruned.
const ACTIVITY_RETENTION_DAYS: i64 = 30;
/// The Activity list is pruned at most this often.
const PRUNE_EVERY_HOURS: i64 = 24;

/// Reads the PR poll interval, in minutes.
pub type PollMinutes = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Clears the "polling" flag even if the poll future is dropped.
struct PollingGuard<'a>(&'a AtomicBool);

impl Drop for PollingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Releases a check's "running" slot even if the run future is dropped.
struct RunningGuard<'a>(&'a Mutex<HashSet<i64>>, i64);

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.1);
    }
}

fn head(s: &str) -> String {
    s.chars().take(120).collect()
}

/// Notification text for a run. A run that timed out or failed to start
/// says so, whatever the alert decision was.
fn run_body(out: &RunOutput, matched: bool, decision: AlertDecision) -> String {
    if out.timed_out {
        "⚠ check timed out".to_string()
    } else if out.exit_code.is_none() {
        format!("⚠ check failed to run: {}", head(&out.stderr))
    } else if decision == AlertDecision::Recovered {
        "✓ recovered".to_string()
    } else if matched {
        format!("⚠ condition matched: {}", head(&out.stdout))
    } else {
        "✓ check passed".to_string()
    }
}

/// The kind of a run's notification; same branches as [`run_body`].
fn run_kind(out: &RunOutput, matched: bool, decision: AlertDecision) -> NotifyKind {
    if out.timed_out || out.exit_code.is_none() {
        NotifyKind::CheckAlert
    } else if decision == AlertDecision::Recovered {
        NotifyKind::CheckOk
    } else if matched {
        NotifyKind::CheckAlert
    } else {
        NotifyKind::CheckOk
    }
}

/// A notification whose level `deliver` sets from the current levels.
fn note(kind: NotifyKind, title: String, body: String, task_id: i64) -> Notification {
    Notification {
        title,
        body,
        task_id,
        kind,
        level: kind.default_level(),
    }
}

impl Scheduler {
    pub fn new(
        service: Service,
        runner: Arc<dyn CommandRunner>,
        notifier: Arc<dyn Notifier>,
    ) -> Scheduler {
        Scheduler {
            service,
            runner,
            notifier,
            running: Mutex::new(HashSet::new()),
            cancel: CancellationToken::new(),
            groups: ProcessGroups::default(),
            workspaces: None,
            mcp_port: None,
            cleaning: Mutex::new(HashSet::new()),
            gh: None,
            polling: AtomicBool::new(false),
            levels: Arc::new(|| Levels::all(Level::Normal)),
            last_prune: Mutex::new(None),
        }
    }

    /// Routes each notification by its kind's level, read from `levels()` at
    /// every delivery. Without it every kind pops up at Normal.
    pub fn with_levels(mut self, levels: LevelsFn) -> Self {
        self.levels = levels;
        self
    }

    /// Polls linked and blocking GitHub PRs with `gh`, each at most every
    /// `interval_minutes()` minutes (read at each tick).
    pub fn with_gh(mut self, gh: Arc<dyn Gh>, interval_minutes: PollMinutes) -> Self {
        self.gh = Some((gh, interval_minutes));
        self
    }

    /// The auto-dotic MCP's current port, read at each launch (Settings can
    /// move the server). Launches whose command has `{mcp_config}` need it.
    pub fn with_mcp_port(mut self, port: Arc<dyn Fn() -> u16 + Send + Sync>) -> Self {
        self.mcp_port = Some(port);
        self
    }

    /// Launches for tasks whose project has a repo run in a worktree under
    /// `root`; the tick removes worktrees of closed tasks.
    pub fn with_workspaces(mut self, git: Arc<dyn Git>, root: PathBuf) -> Self {
        self.workspaces = Some((git, root));
        self
    }

    /// Kills running launches (their runs end interrupted) and stops the
    /// tick loop from firing new hand-offs.
    /// The process groups are SIGKILLed before returning: the app may exit
    /// before the cancelled launch tasks get to do it themselves.
    pub fn shutdown(&self) {
        self.cancel.cancel();
        self.groups.kill_all();
    }

    /// Delivers one notification about `task`; returns the pop-ups shown.
    fn notify_task(&self, task: &crate::Task, kind: NotifyKind, body: String) -> usize {
        self.deliver(vec![note(kind, task.title.clone(), body, task.id)], None)
    }

    /// The only way out to the notifier. Sets each item's level from the
    /// current levels, drops Off items and records the rest in Activity;
    /// Quiet items stop there. The pop-ups go out Urgent first; with
    /// `summary`, more than [`MAX_INDIVIDUAL_NOTIFICATIONS`] at one level
    /// become one summary at that level. Returns how many pop-ups were shown.
    fn deliver(
        &self,
        notes: Vec<Notification>,
        summary: Option<&dyn Fn(usize) -> String>,
    ) -> usize {
        if notes.is_empty() {
            return 0;
        }
        let levels = (self.levels)();
        let notes: Vec<Notification> = notes
            .into_iter()
            .map(|mut n| {
                n.level = levels.get(n.kind);
                n
            })
            .filter(|n| n.level != Level::Off)
            .collect();
        if notes.is_empty() {
            return 0;
        }
        // Activity is a record, never a gate: a failure here still pops up.
        if let Err(e) = self.service.record_notifications(&notes) {
            eprintln!("scheduler: recording notifications failed: {e}");
        }
        let mut sent = 0;
        for level in [Level::Urgent, Level::Normal] {
            let group: Vec<Notification> =
                notes.iter().filter(|n| n.level == level).cloned().collect();
            match summary {
                Some(summary) if group.len() > MAX_INDIVIDUAL_NOTIFICATIONS => {
                    self.notifier.notify(Notification {
                        title: "AuTo-DoTic".into(),
                        body: summary(group.len()),
                        task_id: group[0].task_id,
                        kind: group[0].kind,
                        level,
                    });
                    sent += 1;
                }
                _ => {
                    sent += group.len();
                    for n in group {
                        self.notifier.notify(n);
                    }
                }
            }
        }
        sent
    }

    /// Prunes old Activity rows on the first tick, then at most once every
    /// [`PRUNE_EVERY_HOURS`].
    fn prune_if_due(&self) {
        let now = self.service.now();
        let mut last = self.last_prune.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| now - t <= chrono::Duration::hours(PRUNE_EVERY_HOURS)) {
            return;
        }
        // Marked even on failure, so a broken prune isn't retried every tick.
        *last = Some(now);
        let cutoff = now - chrono::Duration::days(ACTIVITY_RETENTION_DAYS);
        if let Err(e) = self.service.prune_notifications(cutoff) {
            eprintln!("scheduler: pruning notifications failed: {e}");
        }
    }

    /// Marks a refused hand-off failed and says so, unless it was disarmed
    /// meanwhile (then nothing happened worth reporting). Returns whether a
    /// pop-up was shown.
    fn handoff_refused(&self, task_id: i64, trigger: LaunchTrigger, e: &Error) -> bool {
        let reason = refusal_reason(e);
        match self.service.mark_handoff_failed(task_id, trigger, &reason) {
            Ok(Some(task)) => {
                self.notify_task(
                    &task,
                    NotifyKind::LaunchFailed,
                    format!("⚠️ Launch failed for #{task_id}: {reason}"),
                ) > 0
            }
            Ok(None) => false,
            Err(e) => {
                eprintln!("scheduler: marking hand-off of #{task_id} failed: {e}");
                false
            }
        }
    }

    /// Runs a launch that `hand_off` recorded, then records and announces
    /// how it ended. Shutdown interrupts it.
    pub async fn launch(&self, ticket: HandoffTicket) -> LaunchOutcome {
        let HandoffTicket {
            task,
            launcher,
            run_id,
            command,
            workspace,
            mcp,
            ..
        } = ticket;
        let id = task.id;
        self.notify_task(
            &task,
            NotifyKind::HandedOff,
            format!("🤖 Handed #{id} to an agent ({})", launcher.name),
        );
        let cancel = self.cancel.child_token();
        // With a repo the launch runs only in the task's worktree.
        let prepared = match &workspace {
            Some(plan) => self
                .prepare_workspace(id, run_id, plan, &cancel)
                .await
                .map(|(wt, setup)| (Some(wt), setup)),
            None => Ok((launcher.working_dir.as_ref().map(PathBuf::from), None)),
        };
        let mut started = false;
        let (output, interrupted) = match prepared {
            Ok((dir, setup)) => match self.write_mcp_config(mcp.as_ref()) {
                // A config that can't be written fails the run like git would.
                Err(msg) => (with_setup_output(setup, failed_output(msg)), false),
                Ok(()) => {
                    started = true;
                    let (out, interrupted) = self
                        .runner
                        .run_cancellable(
                            &command,
                            dir.as_deref(),
                            Duration::from_secs(launcher.timeout_secs),
                            cancel,
                            &self.groups,
                        )
                        .await;
                    (with_setup_output(setup, out), interrupted)
                }
            },
            Err(failed) => failed,
        };
        // The token and its file go on every outcome, before the run is recorded.
        if let Some(m) = &mcp {
            remove_config(&m.path);
        }
        if let Err(e) = self.service.delete_launch_tokens(run_id) {
            eprintln!("scheduler: deleting the token of launch {run_id} failed: {e}");
        }
        if !started {
            if let Err(e) = self.service.forget_launch_session(run_id) {
                eprintln!("scheduler: clearing the session of launch {run_id} failed: {e}");
            }
        }
        let reason = failure_reason(&output, interrupted);
        let outcome = match self.service.finish_launch(run_id, output, interrupted) {
            Ok(o) => o,
            Err(e) => {
                // The run stays unfinished and is marked interrupted at the
                // next start; claiming an outcome here could be false.
                eprintln!("scheduler: recording launch {run_id} for #{id} failed: {e}");
                return LaunchOutcome::Failed(format!("could not record the launch: {e}"));
            }
        };
        let body = match &outcome {
            LaunchOutcome::Completed => Some((
                NotifyKind::AgentCompleted,
                format!("✅ #{id} completed by an agent"),
            )),
            LaunchOutcome::Incomplete => Some((
                NotifyKind::AgentIncomplete,
                format!("🤖 Agent finished without completing #{id}"),
            )),
            LaunchOutcome::Failed(reason) => Some((
                NotifyKind::LaunchFailed,
                format!("⚠️ Launch failed for #{id}: {reason}"),
            )),
            LaunchOutcome::Interrupted => Some((
                NotifyKind::LaunchFailed,
                format!("⚠️ Launch failed for #{id}: {reason}"),
            )),
            LaunchOutcome::Gone => None,
        };
        if let Some((kind, body)) = body {
            self.notify_task(&task, kind, body);
        }
        outcome
    }

    /// Writes the run's MCP config file (if its launcher uses one) with the
    /// port the MCP server is listening on now.
    fn write_mcp_config(&self, mcp: Option<&LaunchMcp>) -> std::result::Result<(), String> {
        let Some(m) = mcp else {
            return Ok(());
        };
        let Some(port) = &self.mcp_port else {
            return Err("MCP port is not configured".into());
        };
        let port = port();
        if port == 0 {
            return Err("the AuTo-DoTic MCP server isn't running".into());
        }
        write_config(&m.path, port, &m.token)
            .map_err(|e| format!("could not write the MCP config: {e}"))
    }

    /// Creates or reuses the task's worktree, attaches it to the run and runs
    /// the project's setup command if it hasn't succeeded there yet. Returns
    /// the worktree, or the output (and interrupted flag) to finish the run
    /// with instead of starting the launcher.
    async fn prepare_workspace(
        &self,
        task_id: i64,
        run_id: i64,
        plan: &WorkspacePlan,
        cancel: &CancellationToken,
    ) -> std::result::Result<(PathBuf, Option<RunOutput>), (RunOutput, bool)> {
        let fail = |msg: String| (failed_output(msg), false);
        let Some((git, root)) = &self.workspaces else {
            return Err(fail("workspaces are not configured".into()));
        };
        let git = git.as_ref();
        let repo = Path::new(&plan.repo_path);
        let mut live = self
            .service
            .live_workspace(task_id, &plan.repo_path)
            .map_err(|e| fail(e.to_string()))?;
        // Never touch a worktree a cleanup is removing: wait, then re-read
        // the row (it may be gone now, or kept live by the re-check because
        // this run exists). New cleanups skip it while this run is unfinished.
        if let Some(w) = &live {
            if !self.wait_for_cleanup(w.id, cancel).await {
                return Err((interrupted_output(), true));
            }
            live = self
                .service
                .live_workspace(task_id, &plan.repo_path)
                .map_err(|e| fail(e.to_string()))?;
        }
        let reusable = match live {
            // A folder deleted by hand is still registered, or a killed add
            // left it half made: recreate it.
            Some(w)
                if Path::new(&w.path).is_dir()
                    && workspace::is_usable_worktree_of(git, repo, Path::new(&w.path)).await =>
            {
                Some(w)
            }
            _ => None,
        };
        let ws = match reusable {
            Some(w) => w,
            None => {
                if !repo.is_dir() {
                    return Err(fail(format!("project repo not found: {}", plan.repo_path)));
                }
                let project = self
                    .service
                    .workspace_project(plan)
                    .map_err(|e| fail(e.to_string()))?;
                let path = workspace::worktree_dir(root, &project, task_id);
                let base = match &plan.base_branch {
                    Some(b) => b.clone(),
                    None => workspace::default_base(git, repo).await.map_err(fail)?,
                };
                // A new worktree is made on the task's branch (§6.4); a
                // reused one, above, keeps whatever it is on.
                let branch = self
                    .service
                    .prepare_branch_for_handoff(task_id)
                    .map_err(fail)?;
                let ours = self
                    .service
                    .branch_made_for_task(task_id, &branch)
                    .map_err(|e| fail(e.to_string()))?;
                let made =
                    workspace::make_branch_worktree(git, repo, &path, &base, &branch, ours)
                        .await
                        .map_err(fail)?;
                // Recording the row locks the branch; it is refused if the
                // branch was edited since it was stored above. Either way a
                // worktree without its row is taken back, so no branch is
                // left that no row says was made for the task.
                match self.service.begin_workspace(
                    task_id,
                    plan,
                    &path,
                    &made.start,
                    Some(&branch),
                ) {
                    Ok(ws) => ws,
                    Err(e) => {
                        let msg = match e {
                            Error::Invalid(m) => m,
                            e => e.to_string(),
                        };
                        let msg =
                            match workspace::undo_branch_worktree(git, repo, &path, &made).await {
                                Ok(()) => msg,
                                Err(u) => format!("{msg} (cleanup failed: {u})"),
                            };
                        return Err(fail(msg));
                    }
                }
            }
        };
        self.service
            .attach_workspace(run_id, ws.id)
            .map_err(|e| fail(e.to_string()))?;
        let wt = PathBuf::from(&ws.path);
        let mut setup_output = None;
        if let Some(setup) = plan.setup_command.as_deref().filter(|_| !ws.setup_ok) {
            let (out, interrupted) = self
                .runner
                .run_cancellable(
                    setup,
                    Some(&wt),
                    Duration::from_secs(plan.setup_timeout_secs),
                    cancel.clone(),
                    &self.groups,
                )
                .await;
            let ok = !interrupted && !out.timed_out && out.exit_code == Some(0);
            if !interrupted {
                if let Err(e) = self.service.workspace_setup_done(ws.id, ok) {
                    return Err(fail(e.to_string()));
                }
            }
            let mut stored = RunOutput {
                stdout: prefix_lines(SETUP_PREFIX, &out.stdout),
                stderr: prefix_lines(SETUP_PREFIX, &out.stderr),
                ..out
            };
            if !ok {
                // No stderr to show: say why, so the reason reads "setup: …".
                if stored.stderr.is_empty() {
                    stored.stderr =
                        format!("{SETUP_PREFIX}{}\n", failure_reason(&stored, interrupted));
                }
                return Err((stored, interrupted));
            }
            setup_output = Some(stored);
        }
        Ok((wt, setup_output))
    }

    /// Starts one cleanup per live workspace of a closed task that isn't
    /// already being cleaned. Each keeps the worktree if it holds unsaved
    /// work or can't be checked (repo missing, git failing), notifying once;
    /// else removes it. Other errors are retried next tick.
    fn cleanup_workspaces(self: &Arc<Self>) -> Vec<(i64, JoinHandle<()>)> {
        // Continue tokens outlive nothing: drop those of removed workspaces
        // and closed or deleted tasks (kept workspaces included).
        if let Err(e) = self.service.sweep_continue_tokens() {
            eprintln!("scheduler: sweeping continue tokens failed: {e}");
        }
        if self.workspaces.is_none() {
            return Vec::new();
        }
        let candidates = match self.service.workspace_cleanup_candidates() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("scheduler: workspace cleanup candidates failed: {e}");
                return Vec::new();
            }
        };
        let mut started = Vec::new();
        for w in candidates {
            if !self
                .cleaning
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(w.id)
            {
                continue;
            }
            let this = Arc::clone(self);
            let id = w.id;
            started.push((
                id,
                tokio::spawn(async move {
                    let _guard = RunningGuard(&this.cleaning, w.id);
                    if let Err(e) = this.clean_workspace(&w).await {
                        eprintln!("scheduler: cleanup of workspace {} failed: {e}", w.id);
                    }
                }),
            ));
        }
        started
    }

    async fn clean_workspace(&self, w: &TaskWorkspace) -> std::result::Result<(), String> {
        let Some((git, _)) = &self.workspaces else {
            return Ok(());
        };
        let git = git.as_ref();
        let repo = Path::new(&w.repo_path);
        let path = Path::new(&w.path);
        let repo_missing = !repo.is_dir();
        if path.exists() {
            // Without the repo (moved or deleted) or a working git, the
            // worktree can't be checked: keep it, say so once, and leave the
            // decision to a manual "Remove anyway".
            let checked = if repo_missing {
                Err(repo_missing_msg(&w.repo_path))
            } else {
                workspace::unsaved_work(git, path).await
            };
            let reason = match checked {
                Ok(r) => r,
                Err(e) => Some(format!(
                    "{UNCHECKED}: {}",
                    e.lines().next().unwrap_or_default()
                )),
            };
            if let Some(reason) = reason {
                let newly = self
                    .service
                    .keep_workspace(w.id, &reason)
                    .map_err(|e| e.to_string())?;
                if newly {
                    self.deliver(
                        vec![note(
                            NotifyKind::WorkspaceKept,
                            "AuTo-DoTic".into(),
                            format!("Kept workspace for #{}: {reason}", w.task_id),
                            w.task_id,
                        )],
                        None,
                    );
                }
                return Ok(());
            }
        }
        // The task may have been reopened and relaunched while git ran: a
        // launch fired from now on waits for this cleanup (`cleaning`).
        if !self
            .service
            .workspace_removable(w.id)
            .map_err(|e| e.to_string())?
        {
            return Ok(());
        }
        // A missing folder is already gone: this only prunes git's record
        // (nothing to prune when the repo itself is gone).
        if !repo_missing {
            workspace::remove_worktree(git, repo, path, false).await?;
        }
        self.service
            .workspace_removed(w.id)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The user's manual Remove. Holds the workspace's `cleaning` slot for the
    /// whole operation, so a launch that fires meanwhile waits in
    /// `prepare_workspace` and then re-reads the row (re-creating the folder
    /// if need be): the folder is never removed under a running agent.
    pub async fn remove_workspace_manually(
        &self,
        actor: &Actor,
        id: i64,
        force: bool,
    ) -> std::result::Result<(), String> {
        let Some((git, root)) = &self.workspaces else {
            return Err("workspaces are not configured".into());
        };
        if !self
            .cleaning
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id)
        {
            return Err("this workspace is being cleaned up; try again".into());
        }
        let _guard = RunningGuard(&self.cleaning, id);
        let w = self
            .service
            .workspace_for_removal(actor, id)
            .map_err(|e| e.to_string())?;
        let git = git.as_ref();
        let path = Path::new(&w.path);
        let repo = Path::new(&w.repo_path);
        if !repo.is_dir() {
            // git can't help without the repo. A folder that is gone already
            // just needs the row marked removed; one still there is deleted
            // only on "Remove anyway", and only inside the worktrees root.
            if path.exists() {
                if !force {
                    return Err(repo_missing_msg(&w.repo_path));
                }
                remove_orphan_worktree(root, path)?;
            }
        } else {
            if !force && path.exists() {
                match workspace::unsaved_work(git, path).await {
                    Ok(Some(reason)) => return Err(format!("unsaved: {reason}")),
                    Ok(None) => {}
                    Err(e) => return Err(format!("{UNCHECKED}: {e}")),
                }
            }
            workspace::remove_worktree(git, repo, path, force).await?;
        }
        // Re-checks "no launch running" inside its transaction.
        self.service
            .remove_workspace_manually(actor, id)
            .map_err(|e| e.to_string())
    }

    /// Waits until no cleanup is working on workspace `id`. False if the
    /// launch was cancelled meanwhile.
    async fn wait_for_cleanup(&self, id: i64, cancel: &CancellationToken) -> bool {
        loop {
            if !self
                .cleaning
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(&id)
            {
                return true;
            }
            tokio::select! {
                _ = cancel.cancelled() => return false,
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }

    /// Fires each due time hand-off and starts its launch in its own task.
    /// A refused hand-off is marked failed and announced. Nothing fires once
    /// the scheduler is shut down.
    fn fire_time_handoffs(
        self: &Arc<Self>,
        report: &mut TickReport,
    ) -> Vec<(i64, JoinHandle<LaunchOutcome>)> {
        if self.cancel.is_cancelled() {
            return Vec::new();
        }
        let ids = match self.service.due_handoffs() {
            Ok(ids) => ids,
            Err(e) => {
                eprintln!("scheduler: due hand-offs failed: {e}");
                return Vec::new();
            }
        };
        let mut launches = Vec::new();
        for id in ids {
            match self
                .service
                .hand_off(&Actor::System, id, None, LaunchTrigger::Time)
            {
                Ok(ticket) => {
                    let this = Arc::clone(self);
                    launches.push((id, tokio::spawn(async move { this.launch(ticket).await })));
                }
                Err(e) => {
                    report.notifications +=
                        usize::from(self.handoff_refused(id, LaunchTrigger::Time, &e));
                }
            }
        }
        launches
    }

    /// Fires the hand-off of each command-less ready check whose task just
    /// unblocked and starts its launch in its own task. A refused one is
    /// already marked failed; it is announced here. Nothing fires once the
    /// scheduler is shut down.
    fn fire_ready_handoffs(
        self: &Arc<Self>,
        report: &mut TickReport,
    ) -> Vec<(i64, JoinHandle<LaunchOutcome>)> {
        if self.cancel.is_cancelled() {
            return Vec::new();
        }
        let fired = match self.service.fire_ready_on_unblock() {
            Ok(f) => f,
            Err(e) => {
                eprintln!("scheduler: ready hand-offs failed: {e}");
                return Vec::new();
            }
        };
        let mut launches = Vec::new();
        for h in fired {
            match h {
                CheckHandoff::Fired(ticket) => {
                    let id = ticket.task.id;
                    let this = Arc::clone(self);
                    launches.push((id, tokio::spawn(async move { this.launch(ticket).await })));
                }
                CheckHandoff::Failed(t, reason) => {
                    report.notifications += self.notify_task(
                        &t,
                        NotifyKind::LaunchFailed,
                        format!("⚠️ Launch failed for #{}: {reason}", t.id),
                    );
                }
                CheckHandoff::Skipped => {}
            }
        }
        launches
    }

    /// Starts polling the most overdue PR in its own task, unless a poll is
    /// still running (one `gh` at a time) or no `gh` is configured.
    fn poll_pr(self: &Arc<Self>) -> Option<(String, JoinHandle<()>)> {
        let (gh, minutes) = self.gh.as_ref()?;
        if self.cancel.is_cancelled() || self.polling.swap(true, Ordering::SeqCst) {
            return None;
        }
        let interval = Duration::from_secs(minutes().saturating_mul(60));
        let url = match self.service.prs_due(interval) {
            Ok(due) => due.into_iter().next(),
            Err(e) => {
                eprintln!("scheduler: due PRs failed: {e}");
                None
            }
        };
        let Some(url) = url else {
            self.polling.store(false, Ordering::SeqCst);
            return None;
        };
        let (this, gh, u) = (Arc::clone(self), Arc::clone(gh), url.clone());
        let poll = async move {
            let _guard = PollingGuard(&this.polling);
            let result = gh.pr_view(&u).await;
            if let Err(e) = this.service.apply_pr_result(&u, result) {
                eprintln!("scheduler: recording PR {u} failed: {e}");
            }
        };
        Some((url, tokio::spawn(poll)))
    }

    /// Ids of runnable checks that are due. Selection only: `run_check`
    /// re-validates before executing.
    pub fn due_checks(&self) -> Result<Vec<i64>> {
        self.service.due_checks()
    }

    /// Expires claims and fires due reminders right away, then starts each
    /// due check in its own task without waiting for it. Await
    /// [`Tick::finish`] to wait for those runs (tests do; the loop doesn't).
    pub fn tick(self: &Arc<Self>) -> Result<Tick> {
        let mut report = TickReport {
            expired_claims: self.service.expire_claims()?,
            ..Default::default()
        };
        self.prune_if_due();
        for id in self.service.due_reminders()? {
            // One bad row must not stop the rest of the tick.
            match self.service.fire_reminder(id) {
                Ok(Some(task)) => {
                    report.notifications +=
                        self.notify_task(&task, NotifyKind::Reminder, "⏰ reminder".into());
                }
                Ok(None) => {}
                Err(e) => eprintln!("scheduler: reminder {id} failed: {e}"),
            }
        }
        match self.service.take_due_notifications() {
            Ok(tasks) => {
                let notes = tasks
                    .into_iter()
                    .map(|(t, never_matched)| {
                        let body = if never_matched {
                            "📅 due · check stopped, never matched"
                        } else {
                            "📅 due"
                        };
                        note(NotifyKind::DuePassed, t.title, body.into(), t.id)
                    })
                    .collect();
                report.notifications +=
                    self.deliver(notes, Some(&|n| format!("📅 {n} tasks are due")));
            }
            Err(e) => eprintln!("scheduler: due notifications failed: {e}"),
        }
        match self.service.take_approval_notifications() {
            Ok(items) => {
                let notes = items
                    .into_iter()
                    .map(|(task, check)| {
                        note(
                            NotifyKind::CheckApproval,
                            format!("Approval needed: {}", task.title),
                            format!(
                                "{} proposed: {}",
                                check.proposed_by,
                                describe_command(&check)
                            ),
                            task.id,
                        )
                    })
                    .collect();
                report.notifications += self.deliver(
                    notes,
                    Some(&|n| format!("🔔 {n} checks need your approval")),
                );
            }
            Err(e) => eprintln!("scheduler: approval notifications failed: {e}"),
        }
        match self.service.take_proposal_notifications() {
            Ok(items) => {
                let notes = items
                    .into_iter()
                    .map(|(task, p)| {
                        let n = p.changes.len();
                        note(
                            NotifyKind::EditApproval,
                            format!("Approval needed: {}", task.title),
                            format!(
                                "{} proposes {n} change{}",
                                p.agent,
                                if n == 1 { "" } else { "s" }
                            ),
                            task.id,
                        )
                    })
                    .collect();
                report.notifications +=
                    self.deliver(notes, Some(&|n| format!("🔔 {n} edits need your approval")));
            }
            Err(e) => eprintln!("scheduler: proposal notifications failed: {e}"),
        }
        let mut launches = self.fire_time_handoffs(&mut report);
        launches.extend(self.fire_ready_handoffs(&mut report));
        let cleanups = self.cleanup_workspaces();
        let pr_poll = self.poll_pr();
        let checks = self
            .service
            .due_checks()?
            .into_iter()
            .map(|id| {
                let this = Arc::clone(self);
                let run = async move {
                    // Logged here: the scheduler loop never awaits this task.
                    this.run_check(id).await.unwrap_or_else(|e| {
                        eprintln!("scheduler: check {id} failed: {e}");
                        None
                    })
                };
                (id, tokio::spawn(run))
            })
            .collect();
        // Last, so notices queued earlier in this tick go out with it. Work
        // the tick only just spawned (PR poll, check runs) queues its notices
        // after this point; they go out on the next tick.
        match self.service.take_lifecycle_notices() {
            Ok(items) => {
                let notes = items
                    .into_iter()
                    .map(|(task, kind, body)| note(kind, task.title, body, task.id))
                    .collect();
                report.notifications += self.deliver(notes, Some(&|n| format!("{n} task updates")));
            }
            Err(e) => eprintln!("scheduler: lifecycle notifications failed: {e}"),
        }
        Ok(Tick {
            report,
            checks,
            launches,
            cleanups,
            pr_poll,
        })
    }

    /// Runs one check if it is still due and runnable right now, re-read from
    /// the store (the selection may be stale: an agent may have edited the
    /// definition, which makes it `Pending`). `None` means it was skipped.
    /// A check whose previous run is still going is skipped (one concurrent
    /// run per check) and keeps its schedule.
    /// "Test": runs `def` as a real run would (same runner, working
    /// directory, timeout and conditions) and reports what it found. Touches
    /// no store: nothing is recorded, notified, handed off or completed.
    /// The schedule is ignored. Human-only; the app is the only caller.
    pub async fn test_def(&self, role: CheckRole, def: &CheckDef) -> Result<TestOutcome> {
        crate::checks::validate(def, role)?;
        let Some(cmd) = def.command.as_deref() else {
            return Err(Error::Invalid("this check has no command to test".into()));
        };
        let started = tokio::time::Instant::now();
        let output = self
            .runner
            .run(
                cmd,
                def.working_dir.as_deref().map(Path::new),
                Duration::from_secs(def.timeout_secs),
            )
            .await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let conditions = evaluate_each(&def.conditions, &output);
        let matched = evaluate(&def.conditions, def.combinator, &output);
        Ok(TestOutcome {
            output,
            duration_ms,
            conditions,
            matched,
        })
    }

    pub async fn run_check(&self, check_id: i64) -> Result<Option<RunOutcome>> {
        {
            let mut running = self.running.lock().unwrap_or_else(|p| p.into_inner());
            if !running.insert(check_id) {
                return Ok(None);
            }
        }
        let _guard = RunningGuard(&self.running, check_id);
        let Some((check, task)) = self.service.begin_check_run(check_id)? else {
            return Ok(None);
        };

        let started = self.service.now();
        let def = &check.def;
        let (output, matched, last_match, decision, kind, body) = match &def.command {
            None => (
                empty_output(),
                true,
                None,
                AlertDecision::Notify,
                NotifyKind::Reminder,
                "⏰ reminder".to_string(),
            ),
            Some(cmd) => {
                let dir = def.working_dir.as_deref().map(Path::new);
                let out = self
                    .runner
                    .run(cmd, dir, Duration::from_secs(def.timeout_secs))
                    .await;
                let matched = evaluate(&def.conditions, def.combinator, &out);
                let decision = alert_decision(def.notify_mode, check.last_match, matched);
                let kind = run_kind(&out, matched, decision);
                let body = run_body(&out, matched, decision);
                (out, matched, Some(matched), decision, kind, body)
            }
        };
        let notify = decision != AlertDecision::Silent;
        // Recorded first, so the match is persisted whatever the hand-off does.
        let counts = self.service.record_run(
            check_id,
            &check.current_hash(),
            started,
            output,
            matched,
            notify,
            last_match,
        )?;
        // The task became held (blocked or in review) while the command ran:
        // the run is in history, but it decides nothing.
        if !counts {
            return Ok(Some(RunOutcome { notified: false }));
        }
        // The first match before the due time is what hands off or completes.
        let first_match =
            decision == AlertDecision::Notify && matched && task.due_at.is_none_or(|d| started < d);
        if first_match && def.notify_mode == NotifyMode::OnMatchComplete {
            // Only if the definition that matched is still the check's. The
            // task's "done (check matched)" notice replaces the run's.
            if self
                .service
                .complete_on_match(check_id, &check.current_hash())?
                .is_some()
            {
                return Ok(Some(RunOutcome { notified: false }));
            }
        }
        let hands_off = def.notify_mode == NotifyMode::OnMatchHandoff && first_match;
        let mut failed = None;
        if hands_off {
            // Only if the definition that matched is still the check's.
            match self
                .service
                .hand_off_on_match(check_id, &check.current_hash())?
            {
                CheckHandoff::Fired(ticket) => {
                    // The hand-off notifications replace the run's.
                    self.launch(ticket).await;
                    return Ok(Some(RunOutcome { notified: true }));
                }
                CheckHandoff::Failed(t, reason) => failed = Some((t, reason)),
                CheckHandoff::Skipped => {}
            }
        }
        let popups = if notify {
            self.notify_task(&task, kind, body)
        } else {
            0
        };
        if let Some((t, reason)) = failed {
            self.notify_task(
                &t,
                NotifyKind::LaunchFailed,
                format!("⚠️ Launch failed for #{}: {reason}", t.id),
            );
        }
        Ok(Some(RunOutcome {
            notified: popups > 0,
        }))
    }

    /// Ticks until `shutdown`; check runs and launches started by a tick are
    /// detached.
    pub fn spawn(self: Arc<Self>, interval: Duration) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut timer = tokio::time::interval(interval);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = timer.tick() => {}
                    _ = self.cancel.cancelled() => return,
                }
                if let Err(e) = self.tick() {
                    eprintln!("scheduler: tick failed: {e}");
                }
            }
        })
    }
}

/// A run that never started, failing for `msg`.
const UNCHECKED: &str = "couldn't check for unsaved work";

fn repo_missing_msg(repo: &str) -> String {
    format!("the project's repo folder is missing: {repo}")
}

/// Deletes a worktree folder whose repo is gone, refusing any path that is
/// not strictly inside the app's worktrees `root` (both canonicalised), so
/// nothing of the user's own can be deleted this way.
fn remove_orphan_worktree(root: &Path, path: &Path) -> std::result::Result<(), String> {
    let refuse = || {
        format!(
            "refusing to delete {}: it is not in the app's worktrees folder",
            path.display()
        )
    };
    let root = root.canonicalize().map_err(|_| refuse())?;
    let target = path.canonicalize().map_err(|_| refuse())?;
    if target == root || !target.starts_with(&root) {
        return Err(refuse());
    }
    std::fs::remove_dir_all(&target)
        .map_err(|e| format!("couldn't delete {}: {e}", target.display()))
}

fn failed_output(msg: String) -> RunOutput {
    RunOutput {
        stderr: msg,
        ..empty_output()
    }
}

/// Marks setup output stored on a launch run.
const SETUP_PREFIX: &str = "setup: ";

/// Each non-blank line of `s` with `prefix`, newline-terminated.
fn prefix_lines(prefix: &str, s: &str) -> String {
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| format!("{prefix}{l}\n"))
        .collect()
}

/// The launcher's output with a successful setup's (already prefixed)
/// stdout and stderr lines in front of its stdout. Stderr stays the
/// launcher's own, so `failure_reason` still names the launcher's error.
fn with_setup_output(setup: Option<RunOutput>, out: RunOutput) -> RunOutput {
    match setup {
        None => out,
        Some(s) => RunOutput {
            stdout: s.stdout + &s.stderr + &out.stdout,
            truncated: s.truncated || out.truncated,
            ..out
        },
    }
}

fn interrupted_output() -> RunOutput {
    RunOutput {
        stderr: "interrupted".into(),
        ..empty_output()
    }
}

fn empty_output() -> RunOutput {
    RunOutput {
        exit_code: None,
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
        truncated: false,
    }
}

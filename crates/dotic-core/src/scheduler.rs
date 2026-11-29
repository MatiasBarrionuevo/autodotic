//! The 15 s tick: expires stale claims, fires one-shot reminders and starts
//! due, human-approved checks with edge-triggered notifications. Each check
//! runs in its own task, so a slow command never delays reminders, claim
//! expiry or other checks.

use crate::checks::runner::run_command;
use crate::checks::{evaluate, Check, RunOutput};
use crate::notify::{Notification, Notifier};
use crate::service::Service;
use crate::Result;
use async_trait::async_trait;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

/// Above this many notifications of one kind in a tick, send one summary.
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
}

/// Runs commands for real via `run_command`.
pub struct ShellRunner;

#[async_trait]
impl CommandRunner for ShellRunner {
    async fn run(&self, cmd: &str, dir: Option<&Path>, timeout: Duration) -> RunOutput {
        run_command(cmd, dir, timeout).await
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
}

#[cfg(feature = "testing")]
#[async_trait]
impl CommandRunner for FakeRunner {
    async fn run(&self, _cmd: &str, _dir: Option<&Path>, _timeout: Duration) -> RunOutput {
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
}

/// One tick: what it did synchronously (claims, reminders) and the check
/// runs it started.
pub struct Tick {
    pub report: TickReport,
    pub checks: Vec<(i64, JoinHandle<Option<RunOutcome>>)>,
}

impl Tick {
    /// Waits for the check runs this tick started and adds them to the report.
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
        report
    }
}

/// What a single executed check did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    pub notified: bool,
}

pub struct Scheduler {
    service: Service,
    runner: Arc<dyn CommandRunner>,
    notifier: Arc<dyn Notifier>,
    running: Mutex<HashSet<i64>>,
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
        }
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
        for id in self.service.due_reminders()? {
            // One bad row must not stop the rest of the tick.
            match self.service.fire_reminder(id) {
                Ok(Some(task)) => {
                    self.notifier.notify(Notification {
                        title: task.title,
                        body: "⏰ reminder".into(),
                        task_id: task.id,
                    });
                    report.notifications += 1;
                }
                Ok(None) => {}
                Err(e) => eprintln!("scheduler: reminder {id} failed: {e}"),
            }
        }
        match self.service.take_due_notifications() {
            Ok(tasks) => {
                let notes = tasks
                    .into_iter()
                    .map(|(t, never_matched)| Notification {
                        title: t.title,
                        body: if never_matched {
                            "📅 due · check stopped, never matched".into()
                        } else {
                            "📅 due".into()
                        },
                        task_id: t.id,
                    })
                    .collect();
                report.notifications +=
                    self.notify_batch(notes, |n| format!("📅 {n} tasks are due"));
            }
            Err(e) => eprintln!("scheduler: due notifications failed: {e}"),
        }
        match self.service.take_approval_notifications() {
            Ok(items) => {
                let notes = items
                    .into_iter()
                    .map(|(task, check)| Notification {
                        title: format!("Approval needed: {}", task.title),
                        body: format!(
                            "{} proposed: {}",
                            check.proposed_by,
                            describe_command(&check)
                        ),
                        task_id: task.id,
                    })
                    .collect();
                report.notifications +=
                    self.notify_batch(notes, |n| format!("🔔 {n} checks need your approval"));
            }
            Err(e) => eprintln!("scheduler: approval notifications failed: {e}"),
        }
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
        Ok(Tick { report, checks })
    }

    /// Sends each notification, or one summary when more than
    /// [`MAX_INDIVIDUAL_NOTIFICATIONS`] arrive at once. Returns how many were sent.
    fn notify_batch(&self, notes: Vec<Notification>, summary: impl Fn(usize) -> String) -> usize {
        if notes.len() > MAX_INDIVIDUAL_NOTIFICATIONS {
            self.notifier.notify(Notification {
                title: "AuTo-DoTic".into(),
                body: summary(notes.len()),
                task_id: notes[0].task_id,
            });
            return 1;
        }
        let sent = notes.len();
        for n in notes {
            self.notifier.notify(n);
        }
        sent
    }

    /// Runs one check if it is still due and runnable right now, re-read from
    /// the store (the selection may be stale: an agent may have edited the
    /// definition, which makes it `Pending`). `None` means it was skipped.
    /// A check whose previous run is still going is skipped (one concurrent
    /// run per check) and keeps its schedule.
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
        let (output, matched, last_match, decision, body) = match &def.command {
            None => (
                empty_output(),
                true,
                None,
                AlertDecision::Notify,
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
                let body = run_body(&out, matched, decision);
                (out, matched, Some(matched), decision, body)
            }
        };
        let notify = decision != AlertDecision::Silent;
        self.service.record_run(
            check_id,
            &check.current_hash(),
            started,
            output,
            matched,
            notify,
            last_match,
        )?;
        if notify {
            self.notifier.notify(Notification {
                title: task.title,
                body,
                task_id: task.id,
            });
        }
        Ok(Some(RunOutcome { notified: notify }))
    }

    /// Ticks forever; check runs started by a tick are detached.
    pub fn spawn(self: Arc<Self>, interval: Duration) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut timer = tokio::time::interval(interval);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                timer.tick().await;
                if let Err(e) = self.tick() {
                    eprintln!("scheduler: tick failed: {e}");
                }
            }
        })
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
